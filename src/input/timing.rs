use super::{DAY, MS, RANKS, SECOND, in_range};
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_yaml_ng::Value;
use std::collections::BTreeMap;

mod measured;
pub(crate) use measured::log2;
pub use measured::{Curve, Measurement};

/// Convert exact decimal lexemes without floating point timestamp rounding.
pub(crate) fn decimal(text: &str, scale: u64) -> Result<u64, String> {
    let bad = || format!("invalid or unrepresentable decimal {text:?}");
    // JSON emitters use scientific notation for small decimal quantities.
    // Shift the decimal point exactly, without a binary floating-point step.
    if let Some((mantissa, exponent)) = text.split_once(['e', 'E']) {
        let power = exponent.parse::<i32>().map_err(|_| bad())?;
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        if whole.is_empty()
            || mantissa.ends_with('.')
            || !whole
                .bytes()
                .chain(fraction.bytes())
                .all(|d| d.is_ascii_digit())
        {
            return Err(bad());
        }
        let digits = format!("{whole}{fraction}");
        let significant = digits.trim_start_matches('0');
        if significant.is_empty() {
            return Ok(0);
        }
        let point =
            whole.len() as i64 + i64::from(power) - (digits.len() - significant.len()) as i64;
        if !(-18..=20).contains(&point) {
            return Err(bad());
        }
        let expanded = if point <= 0 {
            format!("0.{}{significant}", "0".repeat((-point) as usize))
        } else if point as usize >= significant.len() {
            format!(
                "{significant}{}",
                "0".repeat(point as usize - significant.len())
            )
        } else {
            let (left, right) = significant.split_at(point as usize);
            format!("{left}.{right}")
        };
        return decimal(&expanded, scale);
    }
    let (a, b) = text.split_once('.').unwrap_or((text, ""));
    let b = b.trim_end_matches('0');
    if a.is_empty()
        || text.ends_with('.')
        || !a.bytes().chain(b.bytes()).all(|d| d.is_ascii_digit())
        || b.len() > 18
    {
        return Err(bad());
    }
    let den = 10u128.pow(b.len() as u32);
    let whole = a
        .parse::<u64>()
        .map_err(|_| bad())?
        .checked_mul(scale)
        .ok_or_else(bad)?;
    let frac = b.parse::<u128>().unwrap_or(0) * scale as u128;
    if !frac.is_multiple_of(den) {
        return Err(bad());
    }
    whole.checked_add((frac / den) as u64).ok_or_else(bad)
}
pub(super) fn millis<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    decimal(&String::deserialize(d)?, MS).map_err(serde::de::Error::custom)
}
pub(super) fn optional_millis<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    millis(d).map(Some)
}
pub fn duration_ps(text: &str) -> Result<u64, String> {
    for (unit, n) in [
        ("ps", 1),
        ("ns", 1000),
        ("us", 1_000_000),
        ("µs", 1_000_000),
        ("ms", MS),
        ("s", SECOND),
        ("m", 60 * SECOND),
        ("h", 3600 * SECOND),
    ] {
        if let Some(num) = text.strip_suffix(unit) {
            return decimal(num, n).map_err(|e| format!("invalid duration {text:?}: {e}"));
        }
    }
    Err(format!(
        "invalid duration {text:?}, use ps, ns, us, ms, s, m or h"
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Distribution {
    points: Vec<(u64, u64)>,
    curve: Curve,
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

/// Check internal picoseconds and describe failures in the caller's units.
pub(super) fn check_duration(name: &str, value: u64, low: u64, high: u64) -> Result<u64, String> {
    use super::ms;
    if !(low..=high).contains(&value) {
        return Err(format!(
            "{name} must be in {}..={} ms, got {} ms",
            ms(low),
            ms(high),
            ms(value)
        ));
    }
    Ok(value)
}
impl Values {
    pub(super) fn compile(
        self,
        check: impl FnOnce(u64) -> Result<u64, String>,
    ) -> Result<Distribution, String> {
        let points = match self {
            Self::Fixed(n) => vec![(RANKS, n)],
            Self::Varying(table) => {
                let mut ordered = BTreeMap::new();
                for (i, point) in table.points.into_iter().enumerate() {
                    let rank = percentile(&point.percentile)
                        .filter(|p| *p > 0)
                        .ok_or_else(|| {
                            format!("points[{i}]: invalid percentile {}", point.percentile)
                        })?;
                    if ordered.insert(rank, point.value).is_some() {
                        return Err("percentiles must be distinct".into());
                    }
                }
                let mut p: Vec<_> = ordered.into_iter().collect();
                if p.last().is_none_or(|p| p.0 != RANKS) {
                    return Err("a distribution requires p100".into());
                }
                if p.windows(2).any(|p| p[0].1 > p[1].1) {
                    return Err("percentile values must be nondecreasing".into());
                }
                p.dedup_by(|a, b| {
                    if a.1 == b.1 {
                        b.0 = a.0;
                        true
                    } else {
                        false
                    }
                });
                p
            }
        };
        check(points.last().unwrap().1)?;
        Ok(Distribution {
            points,
            curve: Curve::Step,
        })
    }
}
#[derive(Default)]
pub(super) struct Delays(Option<Values>);
impl<'de> Deserialize<'de> for Delays {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = Value::deserialize(d)?;
        let scale = |v: &mut Value| -> Result<(), D::Error> {
            let n = match v {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => return Err(serde::de::Error::custom("expected milliseconds")),
            };
            *v = Value::from(decimal(&n, MS).map_err(serde::de::Error::custom)?);
            Ok(())
        };
        if let Some(steps) = value.get_mut("points").and_then(Value::as_sequence_mut) {
            for step in steps {
                if let Some(v) = step.get_mut("value") {
                    scale(v)?;
                }
            }
        } else if value.is_number() || value.is_string() {
            scale(&mut value)?;
        }
        Values::deserialize(value)
            .map(|p| Self(Some(p)))
            .map_err(serde::de::Error::custom)
    }
}
impl Delays {
    pub(super) fn compile_delay(self) -> Result<Distribution, String> {
        self.0
            .unwrap_or(Values::Fixed(0))
            .compile(|v| check_duration("network_ms", v, 0, DAY))
    }
}
pub(crate) fn percentile(text: &str) -> Option<u64> {
    decimal(text.strip_prefix('p')?, RANKS / 100)
        .ok()
        .filter(|n| *n <= RANKS)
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
        self.quantile(1 + uniform(draw, RANKS))
    }

    pub fn quantile(&self, rank: u64) -> u64 {
        let rank = rank.min(RANKS);
        let i = self.points.partition_point(|(p, _)| *p < rank);
        let (b, y) = self.points[i];
        if self.curve == Curve::Step || rank == b {
            return y;
        }
        // Every interpolated profile has a p0 predecessor, b > a and y >= x.
        self.curve.between(self.points[i - 1], (b, y), rank)
    }
}
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Backoff {
    #[default]
    Fixed,
    Linear,
    Exponential,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Jitter {
    #[default]
    None,
    Full,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Retry {
    pub max_attempts: usize,
    backoff: Backoff,
    #[serde(rename = "initial_delay_ms", deserialize_with = "millis")]
    initial_delay_ps: u64,
    #[serde(rename = "max_delay_ms", deserialize_with = "millis")]
    max_delay_ps: u64,
    jitter: Jitter,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            max_attempts: 1,
            backoff: Backoff::Fixed,
            initial_delay_ps: 0,
            max_delay_ps: 60 * SECOND,
            jitter: Jitter::None,
        }
    }
}

impl Retry {
    pub(super) fn checked(mut self) -> Result<Self, String> {
        in_range("retry.max_attempts", self.max_attempts, 1, 32)?;
        check_duration("retry.max_delay_ms", self.max_delay_ps, 0, DAY)?;
        check_duration(
            "retry.initial_delay_ms",
            self.initial_delay_ps,
            0,
            self.max_delay_ps,
        )?;
        // Validate even unreachable settings. The executable retry policy
        // depends only on the delays available at retries 1..max_attempts.
        if self.max_attempts == 1 || self.initial_delay_ps == 0 {
            return Ok(Self {
                max_attempts: self.max_attempts,
                ..Self::default()
            });
        }
        self.max_delay_ps = self.delay_ps(self.max_attempts - 1, u64::MAX);
        if self.max_delay_ps == self.initial_delay_ps {
            self.backoff = Backoff::Fixed;
        } else if self.max_delay_ps <= 3 * self.initial_delay_ps {
            // Linear and exponential start at 1x, 2x and both reach
            // any cap up to 3x by the third retry.
            self.backoff = Backoff::Linear;
        }
        Ok(self)
    }

    /// The first retry (attempt two) is index 1. Draw MAX gives the largest
    /// possible delay for static budget analysis, including with full jitter.
    pub fn delay_ps(&self, retry: usize, draw: u64) -> u64 {
        let factor = match self.backoff {
            Backoff::Fixed => 1,
            Backoff::Linear => retry as u64,
            Backoff::Exponential => 1 << retry.saturating_sub(1).min(63),
        };
        let cap = self
            .initial_delay_ps
            .saturating_mul(factor)
            .min(self.max_delay_ps);
        match self.jitter {
            Jitter::None => cap,
            Jitter::Full => uniform(draw, cap + 1),
        }
    }
}

#[cfg(test)]
mod tests;
