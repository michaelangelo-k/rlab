//! Compare facts recorded by the engine. Labels and diagnostic messages are
//! for display only. In particular a missing failure is never proof of a pass.
use super::{Check, Model, Objective, Scenario};
use crate::world::Report;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Gap {
    NoRequests,
    Unfit,
    UnfitRoute { actor: String, route: String },
    CensoredRoute { actor: String, route: String },
}
impl Gap {
    pub fn applies_to(&self, route: &str) -> bool {
        match self {
            Self::UnfitRoute { route: id, .. } | Self::CensoredRoute { route: id, .. } => {
                id == route
            }
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Builtin {
    Capacity(String),
    Acquisition(String, String),
    Budget(Option<String>, String, String),
    Deadline(String),
    Connections(String, usize),
    Pool(String, usize, String),
    Worker(String, usize),
    Queue(String, usize),
    PoolQueue(String, usize, String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Passed,
    Failed,
    Insufficient,
    NotApplicable,
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct WindowEvidence {
    pub(crate) start_ps: u64,
    pub(crate) end_ps: u64,
    pub(crate) attempts: u64,
    pub(crate) failures: u64,
    pub(crate) eligible: u64,
    pub(crate) latency_ps: Option<u64>,
    pub(crate) outcome: Outcome,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ObjectiveEvidence {
    pub(crate) key: String,
    pub(crate) route_id: String,
    pub(crate) rule: Objective,
    pub(crate) windows: Vec<WindowEvidence>,
}

impl ObjectiveEvidence {
    pub(crate) fn definition(&self) -> (&str, u64, u64, &Check) {
        (
            &self.route_id,
            self.rule.window,
            self.rule.need,
            &self.rule.check,
        )
    }

    pub(crate) fn outcome(&self) -> Outcome {
        use Outcome::*;
        if self.windows.iter().any(|w| w.outcome == Failed) {
            Failed
        } else if self.windows.is_empty() || self.windows.iter().any(|w| w.outcome == Insufficient)
        {
            Insufficient
        } else {
            Passed
        }
    }

    // A passing first window cannot stand in for an unobserved second one.
    fn covers(&self, failures: &Self) -> bool {
        failures
            .windows
            .iter()
            .filter(|w| w.outcome == Outcome::Failed)
            .all(|w| {
                self.windows
                    .binary_search_by_key(&w.start_ps, |x| x.start_ps)
                    .is_ok_and(|i| {
                        self.windows[i].outcome == Outcome::Passed
                            && self.windows[i].end_ps == w.end_ps
                    })
            })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Change {
    Introduced,
    Resolved,
    StillFailing,
    Passed,
    Insufficient,
    NotApplicable,
    Added,
    Removed,
    Changed,
    Incomparable,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Comparison {
    pub(crate) key: String,
    pub(crate) before_key: Option<String>,
    pub(crate) after_key: Option<String>,
    pub(crate) before: Outcome,
    pub(crate) after: Outcome,
    pub(crate) change: Change,
}

impl Comparison {
    fn new(
        before_key: Option<&str>,
        after_key: Option<&str>,
        before: Outcome,
        after: Outcome,
        aligned: bool,
    ) -> Self {
        use Outcome::*;
        let change = match (before, after) {
            (Missing, _) => Change::Added,
            (_, Missing) => Change::Removed,
            (NotApplicable, _) | (_, NotApplicable) => Change::NotApplicable,
            (Insufficient, _) | (_, Insufficient) => Change::Insufficient,
            _ if !aligned => Change::Incomparable,
            (Passed, Failed) => Change::Introduced,
            (Failed, Passed) => Change::Resolved,
            (Failed, Failed) => Change::StillFailing,
            (Passed, Passed) => Change::Passed,
        };
        Self {
            key: after_key.or(before_key).unwrap().to_owned(),
            before_key: before_key.map(str::to_owned),
            after_key: after_key.map(str::to_owned),
            before,
            after,
            change,
        }
    }
}

pub(crate) fn changes(checks: &[Comparison], change: Change) -> Vec<String> {
    checks
        .iter()
        .filter(|row| row.change == change)
        .map(|row| row.key.clone())
        .collect()
}

type Run<'a> = (&'a Model, &'a Scenario, &'a Report);

// Built-ins are predicates over specific resources or paths. The engine
// records violations sparsely. Reconstruct the applicable domain once, so
// e.g. deleting a replica cannot resolve its worker saturation.
struct Domain<'a> {
    actors: BTreeMap<&'a str, &'a crate::input::Actor>,
    routes: BTreeMap<&'a str, &'a str>,
    edges: BTreeSet<(&'a str, &'a str)>,
    pools: BTreeSet<(&'a str, String)>,
    pool_queues: BTreeSet<(&'a str, String)>,
    acquisitions: BTreeSet<(&'a str, &'a str)>,
    deadlines: BTreeSet<&'a str>,
    targets: BTreeSet<&'a str>,
    report: &'a Report,
}

impl<'a> Domain<'a> {
    fn new((model, scenario, report): Run<'a>) -> Self {
        let actors = model.actors.iter().map(|a| (a.id.as_str(), a)).collect();
        let routes = model
            .routes
            .iter()
            .map(|r| (r.id.as_str(), r.name.as_str()))
            .collect();
        let mut edges = BTreeSet::new();
        let mut pools = BTreeSet::new();
        let mut pool_queues = BTreeSet::new();
        let mut acquisitions = BTreeSet::new();
        let mut targets = BTreeSet::new();
        let deadlines = scenario
            .workload
            .iter()
            .filter(|s| s.timeout_ps.is_some())
            .map(|s| model.routes[s.entry].id.as_str())
            .collect();
        // The compiler already removed disabled and unreachable steps.
        for (i, calls) in scenario.calls.iter().enumerate() {
            let route = &model.routes[i];
            let actor = &model.actors[route.actor];
            for call in calls {
                let conn = &actor.connections[call.connection];
                let edge = (route.id.as_str(), model.routes[call.target].id.as_str());
                let pool = (actor.id.as_str(), conn.target_identity(model));
                edges.insert(edge);
                targets.insert(edge.1);
                pools.insert(pool.clone());
                if conn.pool.queue.capacity > 0 {
                    acquisitions.insert(edge);
                    pool_queues.insert(pool);
                }
            }
        }
        Self {
            actors,
            routes,
            edges,
            pools,
            pool_queues,
            acquisitions,
            deadlines,
            targets,
            report,
        }
    }

    // Keep sparse rows for failures and unexercised timers. Otherwise a
    // run where neither deployment dispatched the optional call would
    // look like a pass when a different run reports a timeout.
    fn observations(&self) -> BTreeMap<Builtin, (String, Outcome)> {
        let mut rows = self
            .report
            .findings
            .violations
            .iter()
            .filter_map(|(name, finding)| {
                Some((finding.subject.clone()?, (name.clone(), Outcome::Failed)))
            })
            .collect::<BTreeMap<_, _>>();
        for &id in self.deadlines.union(&self.targets) {
            let name = self.routes[id];
            if self
                .report
                .routes
                .get(name)
                .is_none_or(|r| !r.unobserved_timers.is_empty())
            {
                // A missing timer blocks a pass, but cannot erase
                // a timeout observed on another path to this receiver.
                rows.entry(Builtin::Deadline(id.to_owned()))
                    .or_insert_with(|| {
                        (
                            format!("latency_below_timeout {name}"),
                            Outcome::Insufficient,
                        )
                    });
            }
        }
        rows
    }

    fn absent(&self, check: &Builtin) -> Outcome {
        use Builtin::*;
        use Outcome::*;
        let replica =
            |id: &String, n: usize| self.actors.get(id.as_str()).filter(|a| n < a.replicas);
        let edge = |a: &String, b: &String| self.edges.contains(&(a.as_str(), b.as_str()));
        let applicable = match check {
            Capacity(id) => self
                .actors
                .get(id.as_str())
                .is_some_and(|a| a.is_database()),
            Acquisition(a, b) => self.acquisitions.contains(&(a.as_str(), b.as_str())),
            Budget(from, a, b) => {
                edge(a, b)
                    && from.as_ref().map_or_else(
                        || self.deadlines.contains(a.as_str()),
                        |origin| edge(origin, a),
                    )
            }
            Deadline(id) => {
                self.deadlines.contains(id.as_str()) || self.targets.contains(id.as_str())
            }
            Worker(id, n) => replica(id, *n).is_some(),
            Queue(id, n) => replica(id, *n).is_some_and(|a| a.queue.capacity > 0),
            Connections(id, n) => replica(id, *n).is_some_and(|a| a.is_database()),
            Pool(id, n, dst) => {
                replica(id, *n).is_some() && self.pools.contains(&(id.as_str(), dst.clone()))
            }
            PoolQueue(id, n, dst) => {
                replica(id, *n).is_some() && self.pool_queues.contains(&(id.as_str(), dst.clone()))
            }
        };
        if !applicable {
            NotApplicable
        } else if matches!(check, Capacity(_) | Acquisition(..) | Budget(..))
            || !self.report.findings.gaps.iter().any(|g| match check {
                Deadline(id) => g.applies_to(id),
                Worker(a, _) | Queue(a, _) | Pool(a, ..) | PoolQueue(a, ..) | Connections(a, _) => {
                    match g {
                        Gap::UnfitRoute { actor, .. } | Gap::CensoredRoute { actor, .. } => {
                            actor == a
                        }
                        _ => true,
                    }
                }
                _ => false,
            })
        {
            Passed
        } else {
            Insufficient
        }
    }
}

fn objective_rows(before: &Report, after: &Report, aligned: bool) -> Vec<Comparison> {
    let a = &before.findings;
    let b = &after.findings;
    let mut rows = vec![];
    let mut candidates = BTreeMap::<_, BTreeSet<_>>::new();
    for (name, rule) in &b.objectives {
        candidates
            .entry(rule.definition())
            .or_default()
            .insert(name);
    }
    let mut matched = BTreeSet::new();
    let mut unmatched = Vec::new();
    let assess = |rule: &ObjectiveEvidence, gaps: &[Gap]| match rule.outcome() {
        Outcome::Passed if gaps.iter().any(|g| g.applies_to(&rule.route_id)) => {
            Outcome::Insufficient
        }
        outcome => outcome,
    };
    // Match predicates first, even if an author relabelled two objectives
    // at once. Names can only disambiguate duplicate identical predicates.
    for (name, old) in &a.objectives {
        let Some(next) = candidates
            .get_mut(&old.definition())
            .and_then(|names| names.take(name).or_else(|| names.pop_first()))
        else {
            unmatched.push((name, old));
            continue;
        };
        matched.insert(next);
        let new = &b.objectives[next];
        let mut row = Comparison::new(
            Some(&old.key),
            Some(&new.key),
            assess(old, &a.gaps),
            assess(new, &b.gaps),
            aligned,
        );
        if row.change == Change::Introduced && !old.covers(new) {
            row.before = Outcome::Insufficient;
            row.change = Change::Insufficient;
        }
        if row.change == Change::Resolved && !new.covers(old) {
            row.after = Outcome::Insufficient;
            row.change = Change::Insufficient;
        }
        rows.push(row);
    }
    // A changed threshold, window, minimum count or target is a different
    // question. Keep both readings without claiming a transition.
    for (name, old) in unmatched {
        let new = b.objectives.get(name).filter(|_| matched.insert(name));
        let mut row = Comparison::new(
            Some(&old.key),
            new.map(|r| r.key.as_str()),
            assess(old, &a.gaps),
            new.map_or(Outcome::Missing, |r| assess(r, &b.gaps)),
            aligned,
        );
        if new.is_some() {
            row.change = Change::Changed;
        }
        rows.push(row);
    }
    for (name, new) in &b.objectives {
        if !matched.contains(name) {
            rows.push(Comparison::new(
                None,
                Some(&new.key),
                Outcome::Missing,
                assess(new, &b.gaps),
                aligned,
            ));
        }
    }
    rows
}

pub(crate) fn compare(before: Run<'_>, after: Run<'_>, aligned: bool) -> Vec<Comparison> {
    let mut rows = objective_rows(before.2, after.2, aligned);
    let left = Domain::new(before);
    let right = Domain::new(after);
    let old = left.observations();
    let new = right.observations();
    for subject in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        let a = old.get(subject);
        let b = new.get(subject);
        let prior = a.map_or_else(|| left.absent(subject), |(_, outcome)| *outcome);
        let current = b.map_or_else(|| right.absent(subject), |(_, outcome)| *outcome);
        rows.push(Comparison::new(
            a.map(|(key, _)| key.as_str()),
            b.map(|(key, _)| key.as_str()),
            prior,
            current,
            aligned,
        ));
    }
    rows.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    rows
}
