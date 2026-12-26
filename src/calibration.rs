//! Fit once on the observed deployment. Candidate worlds only ever borrow
//! the result. See docs/architecture/calibration.md for the model assumptions.
use crate::{
    input::{
        Distribution, Model, Scenario,
        timing::{Boundary, Curve},
    },
    invariant::{self, Rules},
    world::{self, Report},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod fit;
mod study;
pub(crate) use study::{Evidence, Selection, Study};

#[derive(Clone, Debug, Deserialize, Default, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub baseline: Option<String>,
    seeds: Option<Vec<u64>>,
    lead_percent: Option<Vec<u64>>,
    correlation: Option<Vec<Correlation>>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Correlation {
    Independent,
    Aligned,
    Staggered,
}
impl Correlation {
    pub(crate) fn child(self, parent: u64, own: u64, slot: usize, attempt: usize) -> u64 {
        // A retry gets a fresh draw. Staggered pairs alternate by half a rank
        // space so their highest latency deciles cannot coincide.
        if attempt > 1 {
            return own;
        }
        match self {
            Self::Independent => own,
            Self::Aligned => parent,
            Self::Staggered => parent ^ (((slot % 2) as u64) << 63),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, Default)]
pub(crate) struct Clock {
    pub draw: u64,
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
    timeout_ms: u64,
    floor_ms: u64,
    #[serde(skip)]
    profile: Option<Distribution>,
    #[serde(skip)]
    pending: bool,
    queue_work: Option<u64>,
    // Each breakpoint stores a nonlocal cost, never a request identity.
    bins: Vec<Schedule>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Fit {
    curve: Curve,
    pub correlation: Correlation,
    lead_percent: u64,
    sequential_route: Option<usize>,
    rules: Vec<Option<Rule>>,
    pub evidence: Option<Evidence>,
}
impl Fit {
    pub fn lead(&self, i: usize) -> u64 {
        if self.sequential_route == Some(i) {
            100
        } else {
            self.lead_percent
        }
    }
    pub fn at_cap(&self, i: usize, draw: u64, elapsed: u64) -> bool {
        self.rules[i].as_ref().is_some_and(|rule| {
            elapsed == rule.timeout_ms && rule.profile.as_ref().unwrap().sample(draw) == elapsed
        })
    }
    pub(crate) fn schedule(&self, route: usize, draw: u64) -> Option<(u64, u64)> {
        let rule = self.rules[route].as_ref()?;
        if rule.pending {
            return Some((0, 0));
        }
        if let Some(work) = rule.queue_work {
            return Some((work, 0));
        }
        let parent = rule.profile.as_ref().unwrap().sample(draw);
        if rule.bins.is_empty() {
            return Some((parent, parent * self.lead(route) / 100));
        }
        let i = rule.bins.partition_point(|b| b.from <= draw) - 1;
        let bin = rule.bins[i];
        let slack = parent - bin.wait - bin.critical;
        let lead = slack * self.lead(route) / 100;
        Some((
            if self.lead(route) == 100 {
                slack
            } else {
                parent - bin.wait
            },
            lead,
        ))
    }
    pub(crate) fn restore(&mut self, model: &Model) -> Result<(), String> {
        if self.rules.len() != model.routes.len() || self.lead_percent > 100 {
            return Err("invalid calibration layout".into());
        }
        for (r, rule) in model.routes.iter().zip(&mut self.rules) {
            match (&r.measurement, rule) {
                (Some(measurement), Some(rule)) => {
                    let profile =
                        measurement.with_floor(rule.timeout_ms, self.curve, rule.floor_ms)?;
                    if rule.queue_work.is_some_and(|t| t != profile.min())
                        || rule.bins.len() > fit::MAX_BINS
                        || rule.bins.first().is_some_and(|b| b.from != 0)
                        || rule.bins.windows(2).any(|p| p[0].from >= p[1].from)
                        || rule
                            .bins
                            .iter()
                            .any(|b| b.wait.saturating_add(b.critical) > profile.sample(b.from))
                    {
                        return Err("invalid frozen schedule".into());
                    }
                    rule.profile = Some(profile);
                }
                (None, None) => {}
                _ => return Err(format!("{}: missing or unexpected calibration", r.name)),
            }
        }
        Ok(())
    }
}

fn baseline(m: &Model) -> Result<&Scenario, String> {
    match m.calibration.baseline.as_deref() {
        Some(name) => {
            let b = m
                .scenarios
                .iter()
                .find(|s| s.name == name)
                .ok_or("unknown calibration.baseline")?;
            if !b.events.is_empty() {
                return Err("a named calibration baseline must be free of events".into());
            }
            Ok(b)
        }
        None if m.scenarios.len() == 1 => Ok(&m.scenarios[0]),
        None => {
            Err("select calibration.baseline when using latency_ms with multiple scenarios".into())
        }
    }
}

fn timeouts(m: &Model, s: &Scenario) -> Result<Vec<Option<u64>>, String> {
    let mut caps = vec![None; m.routes.len()];
    let mut visit = Vec::new();
    for stream in &s.workload {
        let i = stream.entry;
        visit.push(i);
        if m.routes[i].measurement.is_some() {
            let cap = stream.deadline_ms.ok_or_else(|| {
                format!(
                    "{}: latency_ms requires workload.deadline_ms",
                    m.routes[i].name
                )
            })?;
            caps[i] = Some(cap.min(caps[i].unwrap_or(cap)));
        }
    }
    let mut seen = vec![false; m.routes.len()];
    while let Some(i) = visit.pop() {
        if std::mem::replace(&mut seen[i], true) {
            continue;
        }
        for c in &s.calls[i] {
            if c.probability_ppm == 0 {
                continue;
            }
            let cap = m.actors[m.routes[i].actor].connections[c.connection].timeout_ms;
            let slot = &mut caps[c.target];
            *slot = Some(cap.min(slot.unwrap_or(cap)));
            visit.push(c.target);
        }
    }
    Ok(caps)
}

fn list<T: Ord>(v: &Option<Vec<T>>, name: &str) -> Result<(), String> {
    if let Some(v) = v
        && (v.is_empty() || v.len() > 64 || v.iter().collect::<BTreeSet<_>>().len() != v.len())
    {
        return Err(format!("calibration.{name} needs 1..=64 distinct values"));
    }
    Ok(())
}

pub(crate) fn validate(m: &Model) -> Result<(), String> {
    let opt = &m.calibration;
    if !m.routes.iter().any(|r| r.measurement.is_some()) {
        return if opt == &Options::default() {
            Ok(())
        } else {
            Err("calibration requires at least one latency_ms".into())
        };
    }
    list(&opt.seeds, "seeds")?;
    list(&opt.correlation, "correlation")?;
    list(&opt.lead_percent, "lead_percent")?;
    if opt.lead_percent.iter().flatten().any(|p| *p > 100) {
        return Err("lead_percent must be in 0..=100".into());
    }
    for s in &m.scenarios {
        timeouts(m, s)?;
    }
    baseline(m)?;
    Ok(())
}

#[derive(Clone, Copy, Default)]
struct Sample {
    draw: u64,
    wait: u64,
    critical: u64,
    duration: u64,
}

#[derive(Default)]
struct Observations {
    count: u64,
    failed: u64,
    censored: u64,
    samples: Vec<Sample>,
}
pub(crate) struct Probe {
    rows: Vec<Observations>,
    capacity: usize,
}
impl Probe {
    fn new(model: &Model) -> Self {
        let n = model
            .routes
            .iter()
            .filter(|r| r.measurement.is_some())
            .count();
        let capacity = (1_000_000 / n.max(1)).min(100_000);
        Self {
            rows: (0..model.routes.len())
                .map(|_| Default::default())
                .collect(),
            capacity,
        }
    }
    pub(crate) fn observe(
        &mut self,
        i: usize,
        boundary: Boundary,
        start: u64,
        now: u64,
        c: &Clock,
        ok: bool,
    ) {
        let row = &mut self.rows[i];
        if !ok && !c.expired {
            row.failed += 1;
            return;
        }
        let origin = match boundary {
            Boundary::Client => start,
            Boundary::Server => c.arrived,
            Boundary::Handler => c.admitted,
        };
        row.censored += u64::from(c.expired);
        let sample = Sample {
            draw: c.draw,
            wait: c.admitted - origin,
            critical: c.joined.map_or(0, |t| t - c.admitted - c.lead),
            duration: now - origin,
        };
        row.count += 1;
        if row.samples.len() < self.capacity {
            row.samples.push(sample);
            return;
        }
        // Deterministic reservoir sampling. Do not select by latency rank
        // or bias toward the first seconds of a long simulation.
        let mut v = row.count.wrapping_mul(0x9e3779b97f4a7c15);
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
        let j = ((u128::from(v ^ (v >> 31)) * row.count as u128) >> 64) as usize;
        if j < self.capacity {
            row.samples[j] = sample;
        }
    }
}
