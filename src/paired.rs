//! Match logical requests and predicate windows before aggregating runs.
//! Each witness names one concrete pair. Coverage and impact are independent.
mod capacity;
use crate::{
    input::{Model, Scenario},
    invariant::{Check, Comparison, ObjectiveEvidence, Outcome, WindowEvidence},
    world::Report,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn same_arrivals(a: &Scenario, b: &Scenario) -> bool {
    a.seed == b.seed && a.pattern == b.pattern && a.burst_gap_ps == b.burst_gap_ps
}

// The shared event declarations have already been compiled for both
// deployments. A workers event may equal one deployment's normal capacity
// and disappear from that side's calendar. Compare the offered requests.
pub(crate) fn aligned(old: &Model, b: &Scenario, new: &Model, a: &Scenario) -> bool {
    same_arrivals(b, a)
        && b.duration_ps == a.duration_ps
        && b.workload.len() == a.workload.len()
        && b.workload.iter().zip(&a.workload).all(|(x, y)| {
            x.id == y.id
                && old.routes[x.entry].id == new.routes[y.entry].id
                && x.start_ps == y.start_ps
                && x.end_ps == y.end_ps
                && x.timeout_ps == y.timeout_ps
                && x.rps == y.rps
                && x.window_ps == y.window_ps
        })
}

// Compiled names on the original are rebound to the proposed vocabulary.
// Include all active branches and every pool that can consume shared database
// sessions. A disconnected, unreferenced actor has no role in this proof.
fn behavior<'a>(m: &'a Model, s: &'a Scenario) -> impl PartialEq + 'a {
    let mut actors = BTreeSet::new();
    let mut nodes = BTreeMap::new();
    let mut routes = BTreeMap::new();
    let mut links = BTreeMap::new();
    let mut pending: Vec<_> = s.workload.iter().map(|w| w.entry).collect();
    let mut add_link = |i: usize, j: usize| {
        let actor = &m.actors[i];
        let mut policy = actor.connections[j].clone();
        let target = &m.actors[policy.target].id;
        policy.target = 0;
        links.insert((&actor.id, target, policy.key), policy);
    };
    while let Some(i) = pending.pop() {
        let r = &m.routes[i];
        if routes.contains_key(&r.id) {
            continue;
        }
        actors.insert(r.actor);
        let mut calls = vec![];
        for (j, c) in s.calls[i].iter().enumerate() {
            pending.push(c.target);
            add_link(r.actor, c.connection);
            let prerequisites = s.gates[i].get(j).map(|g| (&g.unlocks, g.prerequisites));
            calls.push((
                &s.call_ids[i][j],
                &m.routes[c.target].id,
                c.count,
                c.probability_ppm,
                prerequisites,
            ));
        }
        let mut policy = r.clone();
        policy.actor = 0;
        routes.insert(&r.id, (policy, calls));
    }
    let mut warm = BTreeMap::new();
    for (i, a) in m.actors.iter().enumerate() {
        for (j, c) in a.connections.iter().enumerate() {
            if c.pool.min_size > 0
                && actors.contains(&c.target)
                && m.actors[c.target].max_connections().is_some()
            {
                add_link(i, j);
                warm.insert(&a.id, a.replicas);
            }
        }
        if actors.contains(&i) {
            nodes.insert(&a.id, (a.replicas, a.workers, a.queue, a.max_connections()));
        }
    }
    let events = s
        .events
        .iter()
        .filter(|e| actors.contains(&e.actor))
        .map(|e| (&m.actors[e.actor].id, e.start_ps, e.end_ps, e.effect))
        .collect::<Vec<_>>();
    (nodes, routes, links, warm, events)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Regression,
    Excluded,
    NoRegressionObserved,
    Inconclusive,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub(crate) struct Analysis {
    pub checks: Vec<ResultRow>,
    pub executions: usize,
    pub selected: String,
    pub comparison: Vec<Comparison>,
    pub worker_bounds: BTreeMap<String, capacity::Bound>,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct Interval {
    start_ps: u64,
    end_ps: u64,
    before_attempts: u64,
    before_failures: u64,
    after_attempts: u64,
    after_failures: u64,
}
fn timeline(b: &ObjectiveEvidence, a: &ObjectiveEvidence) -> Vec<Interval> {
    let width = b.rule.window;
    let end = b
        .windows
        .last()
        .into_iter()
        .chain(a.windows.last())
        .map(|w| w.end_ps)
        .max()
        .unwrap_or_default();
    if end == 0 {
        return vec![];
    }
    let step = end.div_ceil(width).div_ceil(8).saturating_mul(width);
    let mut result: Vec<_> = (0..end.div_ceil(step))
        .map(|i| Interval {
            start_ps: i * step,
            end_ps: end.min((i + 1).saturating_mul(step)),
            ..Interval::default()
        })
        .collect();
    for w in &b.windows {
        let x = &mut result[(w.start_ps / step) as usize];
        x.before_attempts += w.attempts;
        x.before_failures += w.failures;
    }
    for w in &a.windows {
        let x = &mut result[(w.start_ps / step) as usize];
        x.after_attempts += w.attempts;
        x.after_failures += w.failures;
    }
    result
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct WindowPair {
    witness: String,
    before: WindowEvidence,
    after: WindowEvidence,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ResultRow {
    name: String,
    status: Status,
    method: String,
    before: Option<WindowEvidence>,
    after: Option<WindowEvidence>,
    witness: Option<String>,
    timeline: Vec<Interval>,
    observed_runs: usize,
    regressions: usize,
    insufficient_runs: usize,
    worsened_runs: usize,
    recovered_runs: usize,
    targeted_regressions: usize,
    first_worsening: Option<WindowPair>,
    first_recovery: Option<WindowPair>,
}
fn worsened(c: &Check, b: &WindowEvidence, a: &WindowEvidence) -> bool {
    match c {
        Check::Success(_) => {
            u128::from(a.failures) * u128::from(b.attempts)
                > u128::from(b.failures) * u128::from(a.attempts)
        }
        Check::Latency(..) => a.latency_ps > b.latency_ps,
        Check::Attempts(_) => a.attempts > b.attempts,
        Check::Failures(_) => a.failures > b.failures,
    }
}
impl ResultRow {
    fn record(&mut self, old: &ObjectiveEvidence, new: &ObjectiveEvidence, id: &str) -> bool {
        if old.rule != new.rule || old.route_id != new.route_id {
            self.insufficient_runs += 1;
            return false;
        }
        let mut gap = old.windows.len() != new.windows.len() || old.windows.is_empty();
        let (mut regression, mut worse, mut recovery) = (false, false, false);
        for a in &new.windows {
            let Ok(i) = old
                .windows
                .binary_search_by_key(&a.start_ps, |w| w.start_ps)
            else {
                gap = true;
                continue;
            };
            let b = &old.windows[i];
            if b.end_ps != a.end_ps
                || [b, a]
                    .iter()
                    .any(|w| !matches!(w.outcome, Outcome::Passed | Outcome::Failed))
            {
                gap = true;
                continue;
            }
            if b.outcome == Outcome::Passed && a.outcome == Outcome::Failed {
                regression = true;
                if self.witness.is_none() {
                    self.status = Status::Regression;
                    self.before = Some(b.clone());
                    self.after = Some(a.clone());
                    self.timeline = timeline(old, new);
                    self.witness = Some(id.to_owned());
                }
            }
            let example = || WindowPair {
                witness: id.to_owned(),
                before: b.clone(),
                after: a.clone(),
            };
            if b.outcome == Outcome::Failed && a.outcome == Outcome::Passed {
                recovery = true;
                self.first_recovery.get_or_insert_with(example);
            }
            if b.outcome == Outcome::Failed
                && a.outcome == Outcome::Failed
                && worsened(&old.rule.check, b, a)
            {
                worse = true;
                self.first_worsening.get_or_insert_with(example);
            }
        }
        self.insufficient_runs += usize::from(gap);
        self.observed_runs += usize::from(!gap);
        self.regressions += usize::from(regression);
        self.recovered_runs += usize::from(recovery);
        self.worsened_runs += usize::from(worse);
        regression
    }
}
impl Analysis {
    pub(crate) fn observe(&mut self, old: &Report, new: &Report, id: &str, targeted: bool) -> bool {
        self.executions += 1;
        if self.executions == 1 {
            self.checks = new
                .findings
                .objectives
                .keys()
                .map(|name| ResultRow {
                    name: name.clone(),
                    status: Status::NoRegressionObserved,
                    method: "matched_runs".into(),
                    before: None,
                    after: None,
                    witness: None,
                    timeline: vec![],
                    observed_runs: 0,
                    regressions: 0,
                    insufficient_runs: 0,
                    worsened_runs: 0,
                    recovered_runs: 0,
                    targeted_regressions: 0,
                    first_worsening: None,
                    first_recovery: None,
                })
                .collect()
        }
        let mut found = false;
        for r in &mut self.checks {
            if let (Some(b), Some(a)) = (
                old.findings.objectives.get(&r.name),
                new.findings.objectives.get(&r.name),
            ) {
                if old
                    .findings
                    .gaps
                    .iter()
                    .chain(&new.findings.gaps)
                    .any(|g| g.applies_to(&a.route_id))
                {
                    r.insufficient_runs += 1;
                } else {
                    let regression = r.record(b, a, id);
                    r.targeted_regressions += usize::from(regression && targeted);
                    found |= regression;
                }
            } else {
                r.insufficient_runs += 1
            }
        }
        found
    }
    pub(crate) fn finish(
        &mut self,
        original: (&Model, &Scenario),
        proposed: (&Model, &Scenario),
        requests: u64,
        omitted: bool,
    ) -> Result<(), String> {
        let (m, s) = proposed;
        let same = behavior(original.0, original.1) == behavior(m, s);
        self.worker_bounds = capacity::bounds(m, s, requests)?;
        for row in &mut self.checks {
            if row.status == Status::Regression {
                if same {
                    return Err(
                        "equivalent deployments produced different objective outcomes".into(),
                    );
                }
            } else if omitted || row.insufficient_runs > 0 {
                row.status = Status::Inconclusive;
            } else if same {
                row.status = Status::Excluded;
                row.method = "identical_behavior".into();
            }
        }
        Ok(())
    }
    pub fn lines(&self) -> impl Iterator<Item = String> + '_ {
        self.checks.iter().map(|r| {
            let status = match r.status {
                Status::Regression => "REGRESSION",
                Status::Excluded => "REGRESSION EXCLUDED",
                Status::NoRegressionObserved => "NO REGRESSION OBSERVED",
                Status::Inconclusive => "INCONCLUSIVE",
            };
            let mut line = format!(
                "{status}  {}  ({} of {} matched runs)",
                r.name, r.regressions, self.executions
            );
            if let (Some(b), Some(a)) = (&r.before, &r.after) {
                let ms = crate::input::MS as f64;
                line.push_str(&format!(
                    "  [{}..{}ms)  {}/{} failed → {}/{} failed",
                    a.start_ps as f64 / ms,
                    a.end_ps as f64 / ms,
                    b.failures,
                    b.attempts,
                    a.failures,
                    a.attempts
                ));
                if let (Some(x), Some(y)) = (b.latency_ps, a.latency_ps) {
                    line.push_str(&format!("  {}ms → {}ms", x as f64 / ms, y as f64 / ms))
                }
            }
            if r.worsened_runs > 0 {
                line.push_str(&format!(
                    ". Worsened in {} runs with an existing violation",
                    r.worsened_runs
                ));
            }
            if r.recovered_runs > 0 {
                line.push_str(&format!(". Recovered in {} runs", r.recovered_runs));
            }
            if r.insufficient_runs > 0 {
                line.push_str(&format!(". {} runs lack observations", r.insufficient_runs));
            }
            line
        })
    }
}

/// Return both directions of the set difference and one replayable root
/// per direction. The caller has already checked identical offered traffic.
pub(crate) fn differences(
    old: &Report,
    new: &Report,
) -> Option<(u64, u64, Option<String>, Option<String>)> {
    if old.requests != new.requests {
        return None;
    }
    // An empty or universal failure set fixes the intersection without
    // storing every individual key.
    let first = |r: &Report| r.root_failures.first().map(|x| format!("{x:016x}"));
    if old.failed_requests == 0 {
        return Some((new.failed_requests, 0, first(new), None));
    }
    if new.failed_requests == 0 {
        return Some((0, old.failed_requests, None, first(old)));
    }
    if old.root_failures.len() as u64 != old.failed_requests
        || new.root_failures.len() as u64 != new.failed_requests
    {
        if old.failed_requests == old.requests {
            return Some((0, old.requests - new.failed_requests, None, None));
        }
        if new.failed_requests == new.requests {
            return Some((new.requests - old.failed_requests, 0, None, None));
        }
        return None;
    }
    let compare = |a: &[u64], b: &[u64]| {
        let mut at = 0;
        let mut count = 0;
        let mut first = None;
        for x in a {
            while at < b.len() && b[at] < *x {
                at += 1
            }
            if b.get(at) != Some(x) {
                count += 1;
                first.get_or_insert_with(|| format!("{x:016x}"));
            }
        }
        (count, first)
    };
    let (added, first_added) = compare(&new.root_failures, &old.root_failures);
    let (recovered, first_recovered) = compare(&old.root_failures, &new.root_failures);
    Some((added, recovered, first_added, first_recovered))
}
