//! Infer timing schedules from receiver response percentiles on the original
//! deployment. Freeze the results before running either side of an experiment.
use crate::{
    input::{
        Call, Distribution, Model, RANKS, Scenario,
        timing::{Curve, Measurement},
    },
    invariant::{self, Rules},
    world::{self, Report},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

mod fit;
mod study;
pub(crate) use study::{Evidence, Selection, Study};

/// A replay needs the selected traffic scope, without importing later
/// observations or conclusions from the full study into a snapshot.
#[derive(Serialize, Deserialize)]
pub(crate) struct Scope {
    run_id: String,
    omitted_routes: BTreeSet<String>,
    pub omitted_names: BTreeSet<String>,
}

fn omission_message(ids: &BTreeSet<String>) -> String {
    format!(
        "No compatible timing model. Counts exclude traffic on disconnected routes {}",
        ids.iter().cloned().collect::<Vec<_>>().join(", ")
    )
}

impl Scope {
    pub(crate) fn qualify_snapshot(&self, m: &Model, report: &mut Report) {
        report
            .findings
            .insufficient
            .push(omission_message(&self.omitted_routes));
        for r in &m.routes {
            if self.omitted_routes.contains(&r.id) {
                report.findings.gaps.push(invariant::Gap::UnfitRoute {
                    route: r.id.clone(),
                    actor: m.actors[r.actor].id.clone(),
                });
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Correlation {
    Independent,
    Aligned,
    Staggered,
}
impl Correlation {
    pub(crate) fn child(self, parent: u64, own: u64, shift: bool, attempt: usize) -> u64 {
        if attempt > 1 {
            return own;
        }
        match self {
            Self::Independent => own,
            Self::Aligned => parent,
            Self::Staggered => parent ^ (u64::from(shift) << 63),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Default)]
pub(crate) struct Clock {
    pub draw: u64,
    // Preserve the original descendant rank through a newly variable hop.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inherited: Option<u64>,
    pub arrived: u64,
    pub admitted: u64,
    pub lead: u64,
    pub joined: Option<u64>,
    pub expired: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Schedule {
    from: u64,
    wait: u64,
    critical: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Rule {
    // First-copy phase per active call site, only for staggered schedules.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    shifts: Vec<Option<bool>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    newly_variable: bool,
    curve: Curve,
    upper_ps: u64,
    floor_ps: u64,
    #[serde(skip)]
    profile: Option<Distribution>,
    #[serde(skip)]
    pending: bool,
    // These are elapsed costs inferred from admission and dependency events.
    bins: Vec<Schedule>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Fit {
    curve: Curve,
    correlation: Correlation,
    dispatch_percent: u64,
    sequential_route: Option<usize>,
    rules: Vec<Option<Rule>>,
}
// Assign opposite halves to consecutive variable siblings. Assign every
// baseline position first so newly variable calls cannot redraw old ones.
fn phases(
    calls: &[Call],
    original: impl Fn(usize) -> bool,
    variable: impl Fn(usize) -> bool,
) -> Vec<Option<bool>> {
    let mut result = vec![None; calls.len()];
    let mut shifted = true;
    for existing in [true, false] {
        for (i, c) in calls.iter().enumerate() {
            if original(c.target) == existing && (existing || variable(c.target)) {
                result[i] = Some(shifted);
                shifted ^= c.count % 2 == 1;
            }
        }
    }
    result
}

impl Fit {
    pub(crate) fn child_draw(
        &self,
        parent: (usize, u64),
        step: usize,
        copy: usize,
        own: u64,
        attempt: usize,
    ) -> u64 {
        let shift = self.correlation == Correlation::Staggered
            && self.rules[parent.0]
                .as_ref()
                .expect("admitted parent has a schedule")
                .shifts[step]
                .is_some_and(|first| first ^ (copy % 2 == 1));
        self.correlation.child(parent.1, own, shift, attempt)
    }

    // A fixed hop on a staggered path previously forwarded its parent's
    // rank unchanged. Its own new offset must stop at that hop. A retry
    // starts an independent path on both sides.
    pub(crate) fn inherited_rank(&self, route: usize, attempt: usize, parent: u64) -> Option<u64> {
        (attempt == 1 && self.rules[route].as_ref().is_some_and(|r| r.newly_variable))
            .then_some(parent)
    }

    // Bind by stable route identity. New measurements on one operation
    // change that operation's curve. They cannot refit any caller's schedule.
    fn rebind(
        &self,
        src: &Model,
        dst: &Model,
        s: &Scenario,
        curve: Curve,
        correlation: Correlation,
    ) -> Result<Self, String> {
        let positions = src
            .routes
            .iter()
            .enumerate()
            .map(|(i, r)| (&r.id, i))
            .collect::<BTreeMap<_, _>>();
        let mut result = Self {
            curve: self.curve,
            correlation,
            dispatch_percent: self.dispatch_percent,
            sequential_route: self
                .sequential_route
                .and_then(|i| dst.routes.iter().position(|r| r.id == src.routes[i].id)),
            rules: Vec::with_capacity(dst.routes.len()),
        };
        let mut shifted = vec![false; dst.routes.len()];
        for (i_dst, route) in dst.routes.iter().enumerate() {
            let rule = if let Some(&i) = positions.get(&route.id) {
                let mut rule = self.rules[i].clone();
                if let Some(timing) = rule.as_mut() {
                    let before = &src.routes[i];
                    if correlation == Correlation::Staggered {
                        timing.shifts = phases(
                            &s.calls[i_dst],
                            |j| {
                                positions
                                    .get(&dst.routes[j].id)
                                    .is_some_and(|&k| src.routes[k].measurement.needs_curve())
                            },
                            |j| dst.routes[j].measurement.needs_curve(),
                        );
                        for (call, phase) in s.calls[i_dst].iter().zip(&timing.shifts) {
                            if phase.is_some_and(|first| first || call.count > 1) {
                                shifted[call.target] = true;
                            }
                        }
                    }
                    if before.protocol() != route.protocol() {
                        return Err(format!("{} changed receiving protocol", route.name));
                    }
                    if before.measurement != route.measurement {
                        timing.curve = curve;
                        timing.upper_ps = fit::upper(&route.measurement, curve);
                        timing.profile = Some(route.measurement.with_floor(
                            timing.upper_ps,
                            timing.curve,
                            timing.floor_ps,
                        )?);
                        timing.check()?;
                    }
                }
                rule
            } else {
                None
            };
            result.rules.push(rule);
        }
        // The shifted response and the original costs are two distinct
        // lookups. Validate that pairing for every reachable shifted call.
        if self.correlation == Correlation::Staggered {
            for (i, shifted) in shifted.into_iter().enumerate() {
                if shifted
                    && let Some(rule) = &mut result.rules[i]
                    && positions
                        .get(&dst.routes[i].id)
                        .is_some_and(|&j| !src.routes[j].measurement.needs_curve())
                {
                    rule.newly_variable = true;
                    rule.check()?;
                }
            }
        }
        Ok(result)
    }

    pub fn lead(&self, i: usize) -> u64 {
        if self.sequential_route == Some(i) {
            100
        } else {
            self.dispatch_percent
        }
    }
    pub(crate) fn fixed_ps(&self, i: usize) -> Option<(u64, u64)> {
        let rule = self.rules[i].as_ref()?;
        let p = rule.profile.as_ref()?;
        if rule.pending || rule.bins.len() > 1 || p.min() != p.max() {
            return None;
        }
        self.schedule(i, 0, None)
    }
    pub(crate) fn schedule(
        &self,
        route: usize,
        draw: u64,
        inherited: Option<u64>,
    ) -> Option<(u64, u64)> {
        let rule = self.rules[route].as_ref()?;
        if rule.pending {
            return Some((0, 0));
        }
        let parent = rule.profile.as_ref()?.sample(draw);
        let (wait, critical) = if rule.bins.is_empty() {
            (0, 0)
        } else {
            let original = inherited.unwrap_or(draw);
            let i = rule.bins.partition_point(|b| b.from <= original) - 1;
            (rule.bins[i].wait, rule.bins[i].critical)
        };
        let slack = parent.checked_sub(wait)?.checked_sub(critical)?;
        let fraction = self.lead(route);
        let lead = (u128::from(slack) * u128::from(fraction) / 100) as u64;
        Some((
            if fraction == 100 {
                slack
            } else {
                parent - wait
            },
            lead,
        ))
    }
    pub(crate) fn covers(&self, route: usize) -> bool {
        self.rules[route].is_some()
    }
    pub(crate) fn restore(&mut self, model: &Model, scene: usize) -> Result<(), String> {
        if self.rules.len() != model.routes.len()
            || self.dispatch_percent > 100
            || self.sequential_route.is_some_and(|i| i >= self.rules.len())
        {
            return Err("invalid calibration layout".into());
        }
        for (i, (r, rule)) in model.routes.iter().zip(&mut self.rules).enumerate() {
            if let Some(rule) = rule {
                if self.correlation == Correlation::Staggered
                    && rule.shifts.len() != model.scenarios[scene].calls[i].len()
                {
                    return Err("invalid sibling offsets in recording".into());
                }
                rule.profile = Some(r.measurement.with_floor(
                    rule.upper_ps,
                    rule.curve,
                    rule.floor_ps,
                )?);
                rule.check()?;
            }
        }
        Ok(())
    }
}
impl Rule {
    fn check(&self) -> Result<(), String> {
        let profile = self
            .profile
            .as_ref()
            .ok_or("missing response distribution")?;
        if self.bins.len() > fit::MAX_BINS
            || self.bins.first().is_some_and(|b| b.from != 0)
            || self.bins.windows(2).any(|p| p[0].from >= p[1].from)
            || self.bins.iter().enumerate().any(|(i, b)| {
                let mut rank = b.from;
                if self.newly_variable {
                    // XOR is increasing within each half. Its minimum in
                    // this bin is at the left endpoint or the midpoint.
                    const HALF: u64 = 1 << 63;
                    rank = rank.min(b.from ^ HALF);
                    if b.from < HALF && self.bins.get(i + 1).is_none_or(|next| next.from > HALF) {
                        rank = 0;
                    }
                }
                b.wait.saturating_add(b.critical) > profile.sample(rank)
            })
        {
            return Err("response distribution is shorter than its fitted prerequisites".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct Sample {
    priority: u64,
    draw: u64,
    wait: u64,
    critical: u64,
}

// A quantile test needs two cumulative counts at each supplied point.
// Two ordered searches per observation avoid storing every timestamp.
#[derive(Default)]
struct Observations {
    count: u64,
    failed: u64,
    censored: u64,
    samples: BinaryHeap<Sample>,
    thresholds: Vec<(u64, u64)>,
    counts: Vec<u64>,
}

pub(crate) struct Probe {
    rows: Vec<Observations>,
    capacity: usize,
}
impl Probe {
    fn new(m: &Model, fit: &Fit) -> Self {
        let n = fit.rules.iter().flatten().count();
        let capacity = (1_000_000 / n.max(1)).min(100_000);
        let rows = m
            .routes
            .iter()
            .zip(&fit.rules)
            .map(|(route, rule)| {
                let thresholds = if rule.is_some() {
                    route
                        .measurement
                        .anchors()
                        .into_iter()
                        .map(|(_, x)| {
                            // A fixed response remains exact. For sparse measurements
                            // allow 1% at most, capped at 1ms. No timer is rounded.
                            let tol = if route.latency.min() == route.latency.max() {
                                0
                            } else {
                                (x / 100).min(crate::input::MS)
                            };
                            (x.saturating_sub(tol), x.saturating_add(tol))
                        })
                        .collect()
                } else {
                    vec![]
                };
                Observations {
                    counts: vec![0; 2 * thresholds.len() + 2],
                    thresholds,
                    ..Default::default()
                }
            })
            .collect();
        Self { rows, capacity }
    }
    pub(crate) fn observe(&mut self, i: usize, _start: u64, now: u64, c: &Clock, ok: bool) {
        let row = &mut self.rows[i];
        if !ok {
            if c.expired {
                row.censored += 1
            } else {
                row.failed += 1
            }
            return;
        }
        row.count += 1;
        let x = now - c.arrived;
        let below = row.thresholds.partition_point(|&(lo, _)| lo <= x);
        let through = row.thresholds.partition_point(|&(_, hi)| hi < x);
        row.counts[2 * below] += 1;
        row.counts[2 * through + 1] += 1;
        // Samples are only used to infer schedules. Every successful
        // response has already contributed to the complete CDF counts.
        let mut v = c.draw ^ c.arrived.wrapping_mul(0x9e3779b97f4a7c15);
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
        let sample = Sample {
            priority: v ^ (v >> 31),
            draw: c.draw,
            wait: c.admitted - c.arrived,
            critical: c.joined.map_or(0, |t| t - c.admitted - c.lead),
        };
        if row.samples.len() < self.capacity {
            row.samples.push(sample);
        } else if let Some(mut largest) = row.samples.peek_mut()
            && sample < *largest
        {
            *largest = sample;
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default)]
pub(crate) struct Work {
    pub starts: u64,
    pub scans: u64,
    pub reserved_starts: u64,
    pub reserved_scans: u64,
    pub calibration_passes: usize,
    pub hypotheses: usize,
}
impl Work {
    // Allow all hypotheses two dependency levels and four validation passes.
    const FIT_PASSES: usize = study::MODEL_LIMIT * (2 + 4);
    const STARTS: u64 = 32_000_000_000;
    const SCANS: u64 = 100_000_000_000;
    fn permits(&self, starts: u64, scans: u64) -> bool {
        self.starts
            .saturating_add(self.reserved_starts)
            .saturating_add(starts)
            <= Self::STARTS
            && self
                .scans
                .saturating_add(self.reserved_scans)
                .saturating_add(scans)
                <= Self::SCANS
    }
    fn account(&mut self, r: &Report) {
        self.starts = self.starts.saturating_add(r.operations);
        self.scans = self.scans.saturating_add(r.scans);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shifted_response_cannot_wrap_below_an_inherited_join_cost() {
        let measurement: Measurement = serde_json::from_str(r#"{"p0":"1","p100":"9"}"#).unwrap();
        let ms = crate::input::MS;
        let mut rule = Rule {
            shifts: vec![],
            newly_variable: false,
            curve: Curve::Linear,
            upper_ps: 9 * ms,
            floor_ps: 0,
            profile: Some(measurement.compile(9 * ms, Curve::Linear).unwrap()),
            pending: false,
            bins: vec![
                Schedule {
                    from: 0,
                    wait: 0,
                    critical: ms,
                },
                Schedule {
                    from: 1 << 62,
                    wait: ms,
                    critical: ms,
                },
            ],
        };
        // At the second bin's start, Q is 3 ms. Halfway through
        // the rank space, the shifted response returns to 1 ms.
        assert!(rule.check().is_ok());
        rule.newly_variable = true;
        assert!(rule.check().is_err());
        rule.bins.push(Schedule {
            from: 1 << 63,
            wait: 0,
            critical: ms,
        });
        assert!(rule.check().is_ok());
        rule.bins.last_mut().unwrap().wait = ms;
        assert!(rule.check().is_err());
    }

    #[test]
    fn staggered_draws_balance_copies_and_preserve_original_siblings() {
        let call = |target, count| Call {
            target,
            count,
            key: 0,
            connection: 0,
            probability_ppm: 1_000_000,
        };
        let draw = 0x3210_1234_5678_9abc;
        let opposite = draw ^ (1 << 63);
        let draws = |calls: &[Call], new: bool| {
            let shifts = phases(calls, |i| i == 1, |i| i == 1 || (new && i == 2));
            let mut ranks = vec![];
            for (shift, call) in shifts.iter().zip(calls) {
                for j in 0..call.count {
                    let flip = shift.is_some_and(|first| first ^ (j % 2 == 1));
                    assert_eq!(Correlation::Aligned.child(draw, 1, flip, 1), draw);
                    assert_eq!(Correlation::Staggered.child(draw, 1, flip, 2), 1);
                    ranks.push(Correlation::Staggered.child(draw, 1, flip, 1));
                }
            }
            ranks
        };
        let pair = [opposite, draw];
        assert_eq!(draws(&[call(1, 2)], false), pair);
        assert_eq!(draws(&[call(1, 1), call(1, 1)], false), pair);
        assert_eq!(
            draws(&[call(1, 1), call(1, 2)], false),
            [opposite, draw, opposite]
        );
        assert_eq!(
            draws(&[call(1, 3), call(1, 2)], false),
            [opposite, draw, opposite, draw, opposite]
        );
        let mixed = [call(2, 1), call(1, 1), call(0, 2), call(1, 1)];
        assert_eq!(draws(&mixed, false), [draw, opposite, draw, draw, draw]);
        assert_eq!(draws(&mixed, true), [opposite, opposite, draw, draw, draw]);
    }
}
