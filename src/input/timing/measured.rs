//! Inclusive observations and the assumptions used to interpolate them.
//! See docs/architecture/curves.md for the rank convention and derivation.
use super::{DAY, Distribution, MILLION, Point, in_range, percentile};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_yaml_ng::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Boundary {
    #[default]
    Server,
    Handler,
    Client,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    #[default]
    Exponential,
    Power,
    Linear,
    Step,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Measurement {
    pub boundary: Boundary,
    pub interpolation: Option<Curve>,
    points: Vec<(u64, u64)>,
    source: Source,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
enum Source {
    Percentiles,
    Fixed,
    // Keep track of cumulative counts that were rounded down on the ppm grid.
    Histogram { fractional: Vec<bool> },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bin {
    value: u64,
    count: u64,
}

fn field<T: DeserializeOwned>(name: &str, value: Value) -> Result<T, String> {
    serde_path_to_error::deserialize(value).map_err(|e| format!("{name}: {e}"))
}

impl<'de> Deserialize<'de> for Measurement {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        Self::parse(Value::deserialize(input)?).map_err(serde::de::Error::custom)
    }
}

impl Measurement {
    fn parse(value: Value) -> Result<Self, String> {
        if let Some(ms) = value.as_u64() {
            return Ok(Self {
                boundary: Boundary::Server,
                interpolation: None,
                points: vec![(MILLION, in_range("latency_ms", ms, 0, DAY)?)],
                source: Source::Fixed,
            });
        }
        let Value::Mapping(mut map) = value else {
            return Err("expected whole milliseconds, percentiles or a histogram".into());
        };
        let boundary = map
            .remove("boundary")
            .map(|v| field("boundary", v))
            .transpose()?
            .unwrap_or_default();
        let interpolation = map
            .remove("interpolation")
            .map(|v| field("interpolation", v))
            .transpose()?;
        if let Some(bins) = map.remove("histogram") {
            if interpolation.is_some() || !map.is_empty() {
                return Err("histogram accepts only boundary alongside the bins".into());
            }
            let (points, source) = histogram(field("histogram", bins)?)?;
            return Ok(Self {
                boundary,
                interpolation: None,
                points,
                source,
            });
        }
        let observations = if let Some(points) = map.remove("points") {
            if !map.is_empty() {
                return Err("use either points or named percentiles".into());
            }
            field::<Vec<Point>>("points", points)?
        } else {
            map.into_iter()
                .map(|(key, value)| {
                    let name = key.as_str().ok_or("expected a percentile name")?;
                    Ok::<_, String>(Point {
                        percentile: name.to_owned(),
                        value: field(name, value)?,
                    })
                })
                .collect::<Result<_, _>>()?
        };
        let mut ordered = BTreeMap::new();
        for point in observations {
            let rank = percentile(&point.percentile)
                .ok_or_else(|| format!("invalid percentile {}", point.percentile))?;
            let ms = in_range(&point.percentile, point.value, 0, DAY)?;
            if ordered.insert(rank, ms).is_some() {
                return Err(format!("duplicate percentile {}", point.percentile));
            }
        }
        let points: Vec<_> = ordered.into_iter().collect();
        if points.last().is_none_or(|p| p.0 == 0) {
            return Err("supply at least one positive percentile".into());
        }
        if points.windows(2).any(|p| p[0].1 > p[1].1) {
            return Err("latencies must be nondecreasing by percentile".into());
        }
        Ok(Self {
            boundary,
            interpolation,
            points,
            source: Source::Percentiles,
        })
    }

    /// The caller supplies the observation timeout and an exploration curve.
    /// Neither synthetic endpoint becomes evidence for a later fit.
    pub fn compile(&self, timeout_ms: u64, curve: Curve) -> Result<Distribution, String> {
        self.with_floor(timeout_ms, curve, 0)
    }

    pub(crate) fn with_floor(
        &self,
        timeout_ms: u64,
        curve: Curve,
        floor: u64,
    ) -> Result<Distribution, String> {
        in_range("timeout_ms", timeout_ms, 1, DAY)?;
        let &(rank, observed) = self.points.last().unwrap();
        if observed > timeout_ms {
            return Err(format!(
                "observed latency {observed} ms exceeds timeout {timeout_ms} ms"
            ));
        }
        if floor > self.points[0].1 {
            return Err(format!(
                "observed required path floor {floor}ms exceeds the first measurement {}ms",
                self.points[0].1
            ));
        }
        if self.is_empirical() {
            return Distribution::from_points(self.points.clone());
        }
        let mut points = self.points.clone();
        if points[0].0 > 0 {
            points.insert(0, (0, floor));
        }
        if rank < MILLION {
            points.push((MILLION, timeout_ms));
        }
        Ok(Distribution {
            points,
            curve: self.interpolation.unwrap_or(curve),
        })
    }

    pub fn is_empirical(&self) -> bool {
        self.source != Source::Percentiles
    }

    pub fn needs_curve(&self) -> bool {
        !self.is_empirical() && self.interpolation.is_none()
    }

    pub fn anchors(&self) -> Vec<(u64, u64)> {
        self.points.iter().copied().filter(|p| p.0 > 0).collect()
    }

    /// Inclusive deadline (duration >= deadline). Bounds are in ppm and
    /// apply to the observation boundary, before any scenario changes.
    pub fn timeout_bounds(&self, deadline_ms: u64) -> (u64, u64) {
        if deadline_ms == 0 {
            return (MILLION, MILLION);
        }
        let split = self.points.partition_point(|p| p.1 < deadline_ms);
        let below = if split == 0 {
            0
        } else {
            self.points[split - 1].0
        };
        let upper = MILLION - below;
        let lower = match &self.source {
            Source::Fixed => upper,
            Source::Histogram { fractional } => {
                upper - u64::from(split > 0 && fractional[split - 1])
            }
            Source::Percentiles => self.points.get(split).map_or(0, |p| MILLION - p.0),
        };
        (lower, upper)
    }
}

type Histogram = (Vec<(u64, u64)>, Source);

fn histogram(mut bins: Vec<Bin>) -> Result<Histogram, String> {
    if bins.is_empty() {
        return Err("histogram requires at least one bin".into());
    }
    bins.sort_unstable_by_key(|bin| bin.value);
    if bins.windows(2).any(|pair| pair[0].value == pair[1].value) {
        return Err("histogram durations must be distinct".into());
    }
    let total: u128 = bins.iter().map(|bin| u128::from(bin.count)).sum();
    let mut cumulative = 0u128;
    let mut points = Vec::with_capacity(bins.len());
    let mut fractional = Vec::with_capacity(bins.len());
    for bin in bins {
        let ms = in_range("histogram.value", bin.value, 0, DAY)?;
        let weight = u128::from(bin.count) * u128::from(MILLION);
        if weight == 0 || weight < total {
            return Err("each histogram count must cover at least one part per million".into());
        }
        cumulative += weight;
        fractional.push(!cumulative.is_multiple_of(total));
        points.push(((cumulative / total) as u64, ms));
    }
    Ok((points, Source::Histogram { fractional }))
}

impl Curve {
    pub(super) fn between(self, (a, x): (u64, u64), (b, y): (u64, u64), rank: u64) -> u64 {
        debug_assert!(a < rank && rank < b);
        if x == y {
            return y;
        }
        if self == Self::Linear {
            return x + ((rank - a) * (y - x)).div_ceil(b - a);
        }
        // At p100 the survivor count is zero. Shift all three counts in
        // that interval by one rank to give the log a finite endpoint.
        let end = MILLION + u64::from(b == MILLION);
        let base = log2(end - a);
        let part = u128::from(base - log2(end - rank));
        let span = u128::from(base - log2(end - b));
        if self == Self::Power && x > 0 {
            // Smallest whole tick t with log(t/x) >= part/span * log(y/x).
            let start = log2(x);
            let scaled = part * u128::from(log2(y) - start);
            let (mut lo, mut hi) = (x, y);
            while lo < hi {
                let t = (lo + hi) / 2;
                if u128::from(log2(t) - start) * span < scaled {
                    lo = t + 1;
                } else {
                    hi = t;
                }
            }
            lo
        } else {
            x + (part * u128::from(y - x)).div_ceil(span) as u64
        }
    }
}

// Q59 logarithms. A shared table avoids per-request transcendental calls
// and keeps rank selection identical across hosts. For 1 <= v <= DAY the
// integer part is <= 26 and adjacent integers have distinct logarithms.
const BITS: usize = 59;
const SIZE: u64 = 4096;
static LOGS: [u64; SIZE as usize + 1] = {
    let mut table = [0; SIZE as usize + 1];
    let mut i = 0;
    while i < SIZE {
        // Start with 1 + i/SIZE in Q63. Squaring shifts the logarithm's
        // next bit into its integer part. Normalize back to [1,2) each time.
        let mut v = (1u128 << 63) + ((i as u128) << 63) / SIZE as u128;
        let mut bits = 0;
        let mut j = 0;
        while j < BITS {
            v = (v * v) >> 63;
            let bit = v >> 64;
            v >>= bit;
            bits = bits * 2 + bit as u64;
            j += 1;
        }
        table[i as usize] = bits;
        i += 1;
    }
    table[SIZE as usize] = 1 << BITS;
    table
};

fn log2(value: u64) -> u64 {
    let exponent = value.ilog2();
    let unit = 1 << exponent;
    let scaled = (value - unit) * SIZE;
    let i = (scaled >> exponent) as usize;
    let remainder = scaled & (unit - 1);
    let base = (u64::from(exponent) << BITS) + LOGS[i];
    if remainder == 0 {
        return base;
    }
    // Interpolate with log2(1+t) around the left knot. Linear interpolation
    // here can move a result by seconds for narrow ranks and day-long values.
    // 0 < t < 1/4096, so the first discarded term is < 2^-61 in real units.
    const LOG2_E: u128 = 831_657_068_615_270_156; // round(2^59 / ln(2))
    let t = (u128::from(remainder) << BITS) / u128::from(unit * (SIZE + i as u64));
    let t2 = (t * t) >> BITS;
    let t3 = (t2 * t) >> BITS;
    let t4 = (t2 * t2) >> BITS;
    let ln = t - t2 / 2 + t3 / 3 - t4 / 4;
    base + ((ln * LOG2_E) >> BITS) as u64
}
