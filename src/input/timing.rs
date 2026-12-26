use super::{DAY, MILLION, in_range};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_yaml_ng::Value;
use std::collections::BTreeMap;

mod measured;
pub use measured::{Boundary, Curve, Measurement};

pub fn duration_ms(text: &str) -> Result<u64, String> {
    let parsed = [("ms", 1), ("s", 1000), ("m", 60_000)]
        .into_iter()
        .find_map(|(suffix, factor)| text.strip_suffix(suffix).map(|s| (s, factor)));
    parsed
        .and_then(|(digits, factor)| {
            if !digits.bytes().all(|d| d.is_ascii_digit()) {
                return None;
            }
            digits.parse::<u64>().ok()?.checked_mul(factor)
        })
        .ok_or_else(|| format!("invalid duration {text:?}, use whole ms, s or m"))
}

#[derive(Debug, Clone)]
pub struct Distribution {
    points: Vec<(u64, u64)>,
    curve: Curve,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Interpolation {
    Linear,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Point {
    percentile: String,
    value: u64,
}

// A distribution is either a number or a record. Deserializing the
// record through an untagged enum would accept positional tuples in
// place of named percentile points and discard the failing field path.
pub(super) enum ScalarOr<T> {
    Fixed(u64),
    Varying(T),
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for ScalarOr<T> {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(input)?;
        if let Some(n) = value.as_u64() {
            return Ok(Self::Fixed(n));
        }
        serde_path_to_error::deserialize(value)
            .map(Self::Varying)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Percentiles {
    pub points: Vec<Point>,
}

pub(super) type Values = ScalarOr<Percentiles>;

// Only service and database work can opt into a continuous quantile curve.
// Network delays and workload rates retain their discrete input schema.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LatencyProfile {
    points: Vec<Point>,
    interpolation: Option<Interpolation>,
}
pub(super) type Latency = ScalarOr<LatencyProfile>;

impl From<Percentiles> for LatencyProfile {
    fn from(p: Percentiles) -> Self {
        Self {
            points: p.points,
            interpolation: None,
        }
    }
}

impl Default for Values {
    fn default() -> Self {
        Self::Fixed(0)
    }
}

impl<T: Into<LatencyProfile>> ScalarOr<T> {
    pub(super) fn compile(self, limit: u64) -> Result<Distribution, String> {
        let distribution = match self {
            Self::Fixed(n) => Distribution {
                points: vec![(MILLION, n)],
                curve: Curve::Step,
            },
            Self::Varying(table) => table.into().compile()?,
        };
        in_range("distribution maximum", distribution.max(), 0, limit)?;
        Ok(distribution)
    }
}

impl LatencyProfile {
    fn compile(self) -> Result<Distribution, String> {
        let mut ranks = BTreeMap::new();
        for (i, point) in self.points.into_iter().enumerate() {
            let p = percentile(&point.percentile)
                .filter(|&p| p > 0 || self.interpolation.is_some())
                .ok_or_else(|| {
                    let min = if self.interpolation.is_some() {
                        "p0"
                    } else {
                        "p0.0001"
                    };
                    format!(
                        "points[{i}]: invalid percentile {}, expected {min} through p100",
                        point.percentile
                    )
                })?;
            if let Some((first, _)) = ranks.insert(p, (i, point.value)) {
                return Err(format!(
                    "percentiles must be distinct at points[{first}] and points[{i}]"
                ));
            }
        }
        let points: Vec<_> = ranks
            .into_iter()
            .map(|(p, (_, value))| (p, value))
            .collect();
        if !matches!(points.last(), Some((MILLION, _))) {
            return Err("a distribution requires p100".into());
        }
        if points.windows(2).any(|p| p[0].1 > p[1].1) {
            return Err("percentiles must be distinct with nondecreasing values".into());
        }
        if self.interpolation.is_some() && points[0].0 != 0 {
            return Err("linear interpolation requires p0 and p100 bounds".into());
        }
        Ok(Distribution {
            points,
            curve: match self.interpolation {
                None => Curve::Step,
                Some(Interpolation::Linear) => Curve::Linear,
            },
        })
    }
}

// Percentile precision is one part per million. Use integer arithmetic at
// both ends so a percentile threshold has the same meaning on every host.
fn percentile(key: &str) -> Option<u64> {
    let p = key.strip_prefix('p')?;
    let (whole, frac) = match p.split_once('.') {
        Some((_, "")) => return None,
        Some(pair) => pair,
        None => (p, ""),
    };
    if whole.len() > 3
        || frac.len() > 4
        || !(whole.bytes().chain(frac.bytes())).all(|d| d.is_ascii_digit())
    {
        return None;
    }
    let integer = whole.parse::<u64>().ok()?;
    let fraction = frac.bytes().fold(0u64, |n, d| 10 * n + (d - b'0') as u64);
    let ppm = 10_000 * integer + fraction * 10u64.pow(4 - frac.len() as u32);
    (ppm <= MILLION).then_some(ppm)
}

fn uniform(draw: u64, width: u64) -> u64 {
    ((draw as u128 * width as u128) >> 64) as u64
}

impl Distribution {
    /// Bounds of the declared profile, including p0 when present.
    pub fn min(&self) -> u64 {
        self.points[0].1
    }
    pub fn max(&self) -> u64 {
        self.points.last().unwrap().1
    }
    pub fn is_fixed(&self) -> bool {
        self.points.len() == 1
    }

    pub fn sample(&self, draw: u64) -> u64 {
        if self.is_fixed() {
            return self.min();
        }
        // The rank is one-based. Each upper knot owns its exact boundary.
        self.quantile(1 + uniform(draw, MILLION))
    }

    pub fn quantile(&self, rank: u64) -> u64 {
        let rank = rank.min(MILLION);
        let i = self.points.partition_point(|(p, _)| *p < rank);
        let (b, y) = self.points[i];
        if self.curve == Curve::Step || rank == b {
            return y;
        }
        // Every interpolated profile has a p0 predecessor, b > a and y >= x.
        self.curve.between(self.points[i - 1], (b, y), rank)
    }

    /// Construct a fitted staircase. A step owns (previous rank, rank].
    pub fn from_points(points: Vec<(u64, u64)>) -> Result<Self, String> {
        if points.first().is_none_or(|p| p.0 == 0)
            || points.last().is_none_or(|p| p.0 != MILLION || p.1 > DAY)
            || points
                .windows(2)
                .any(|p| p[0].0 >= p[1].0 || p[0].1 > p[1].1)
        {
            return Err("fitted latency needs increasing positive ranks ending at p100 and nondecreasing values up to one day".into());
        }
        Ok(Self {
            points,
            curve: Curve::Step,
        })
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Backoff {
    #[default]
    Fixed,
    Linear,
    Exponential,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Jitter {
    #[default]
    None,
    Full,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Retry {
    pub max_attempts: usize,
    backoff: Backoff,
    initial_delay_ms: u64,
    max_delay_ms: u64,
    jitter: Jitter,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            max_attempts: 1,
            backoff: Backoff::Fixed,
            initial_delay_ms: 0,
            max_delay_ms: 60_000,
            jitter: Jitter::None,
        }
    }
}

impl Retry {
    pub(super) fn checked(self) -> Result<Self, String> {
        in_range("retry.max_attempts", self.max_attempts, 1, 32)?;
        in_range("retry.max_delay_ms", self.max_delay_ms, 0, DAY)?;
        in_range(
            "retry.initial_delay_ms",
            self.initial_delay_ms,
            0,
            self.max_delay_ms,
        )?;
        Ok(self)
    }

    /// The first retry (attempt two) is index 1. Draw MAX gives the largest
    /// possible delay for static budget analysis, including with full jitter.
    pub fn delay_ms(&self, retry: usize, draw: u64) -> u64 {
        let factor = match self.backoff {
            Backoff::Fixed => 1,
            Backoff::Linear => retry as u64,
            Backoff::Exponential => 1 << retry.saturating_sub(1).min(63),
        };
        let cap = self
            .initial_delay_ms
            .saturating_mul(factor)
            .min(self.max_delay_ms);
        match self.jitter {
            Jitter::None => cap,
            Jitter::Full => uniform(draw, cap + 1),
        }
    }
}

#[cfg(test)]
mod tests;
