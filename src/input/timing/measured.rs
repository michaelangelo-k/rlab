//! Named percentiles of inclusive response time, at the receiver.
use super::{DAY, Distribution, RANKS, check_duration, millis, percentile};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    #[default]
    Exponential,
    Linear,
    Step,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Measurement {
    points: Vec<(u64, u64)>,
}
#[derive(Deserialize)]
struct Duration(#[serde(deserialize_with = "millis")] u64);
impl<'de> Deserialize<'de> for Measurement {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let values = BTreeMap::<String, Duration>::deserialize(input)?;
        if values.is_empty() {
            return Err(D::Error::custom("expected a nonempty percentile map"));
        }
        let mut ordered = BTreeMap::new();
        for (label, Duration(ps)) in values {
            let rank = percentile(&label)
                .ok_or_else(|| D::Error::custom(format!("invalid percentile {label}")))?;
            check_duration(&label, ps, 0, DAY).map_err(D::Error::custom)?;
            if ordered.insert(rank, ps).is_some() {
                return Err(D::Error::custom(format!("duplicate percentile {label}")));
            }
        }
        let points: Vec<_> = ordered.into_iter().collect();
        if points.windows(2).any(|p| p[0].1 > p[1].1) {
            return Err(D::Error::custom(
                "latencies must be nondecreasing by percentile",
            ));
        }
        // Equal endpoint measurements determine the entire distribution.
        // Validate every knot before discarding redundant intermediate ranks.
        let mut profile = Self { points };
        if !profile.needs_curve() {
            profile.points = vec![(0, profile.upper()), (RANKS, profile.upper())];
        }
        Ok(profile)
    }
}
impl Measurement {
    pub fn upper(&self) -> u64 {
        self.points.last().unwrap().1
    }
    pub fn compile(&self, upper_ps: u64, curve: Curve) -> Result<Distribution, String> {
        self.with_floor(upper_ps, curve, 0)
    }
    pub(crate) fn with_floor(
        &self,
        upper_ps: u64,
        curve: Curve,
        floor: u64,
    ) -> Result<Distribution, String> {
        if floor > self.points[0].1 {
            return Err("required path exceeds the first measurement".into());
        }
        let mut points = self.points.clone();
        if points[0].0 != 0 {
            points.insert(0, (0, floor));
        }
        if points.last().unwrap().0 < RANKS {
            points.push((RANKS, self.upper().max(upper_ps.min(DAY))));
        }
        if points[0].1 == points.last().unwrap().1 {
            points = vec![(RANKS, points[0].1)];
        }
        Ok(Distribution { points, curve })
    }
    pub fn anchors(&self) -> Vec<(u64, u64)> {
        self.points.clone()
    }
    pub fn needs_curve(&self) -> bool {
        self.points[0].0 > 0
            || self.points.last().unwrap().0 < RANKS
            || self.points[0].1 != self.upper()
    }
    pub fn timeout_bounds(&self, ps: u64) -> (u64, u64) {
        let split = self.points.partition_point(|p| p.1 < ps);
        let below = if split == 0 {
            0
        } else {
            self.points[split - 1].0
        };
        let above = self.points.get(split).map_or(RANKS, |p| p.0);
        let scale = RANKS / 1_000_000;
        ((RANKS - above) / scale, (RANKS - below).div_ceil(scale))
    }
}
impl Curve {
    pub(super) fn between(self, (a, x): (u64, u64), (b, y): (u64, u64), rank: u64) -> u64 {
        debug_assert!(a < rank && rank < b);
        if x == y {
            return y;
        }
        if self == Self::Linear {
            return x
                + (u128::from(rank - a) * u128::from(y - x)).div_ceil(u128::from(b - a)) as u64;
        }
        // At p100 the survivor count is zero. Shift all three counts in
        // that interval by one rank to give the log a finite endpoint.
        let end = RANKS + u64::from(b == RANKS);
        let base = log2(end - a);
        let part = u128::from(base - log2(end - rank));
        let span = u128::from(base - log2(end - b));
        x + (part * u128::from(y - x)).div_ceil(span) as u64
    }
}

// Q57 for logarithms of rank counts and open-interval random draws.
const BITS: usize = 57;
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

pub(crate) fn log2(value: u64) -> u64 {
    let exponent = value.ilog2();
    let unit = 1 << exponent;
    let scaled = u128::from(value - unit) * u128::from(SIZE);
    let i = (scaled >> exponent) as usize;
    let remainder = scaled & u128::from(unit - 1);
    let base = (u64::from(exponent) << BITS) + LOGS[i];
    if remainder == 0 {
        return base;
    }
    // Interpolate with log2(1+t) around the left knot. Linear interpolation
    // here can move a result by seconds for narrow ranks and day-long values.
    // 0 < t < 1/4096, so the first discarded term is < 2^-61 in real units.
    const LOG2_E: u128 = 207_914_267_153_817_539; // round(2^57 / ln(2))
    let t = (remainder << BITS) / (u128::from(unit) * u128::from(SIZE + i as u64));
    let t2 = (t * t) >> BITS;
    let t3 = (t2 * t) >> BITS;
    let t4 = (t2 * t2) >> BITS;
    let ln = t - t2 / 2 + t3 / 3 - t4 / 4;
    base + ((ln * LOG2_E) >> BITS) as u64
}
