//! Built-in constraints and route objectives have different authors. Validate
//! both once, then evaluate the same resolved predicates in run and replay.
mod evidence;
pub(crate) use evidence::*;

use crate::experiment::capacity::{Capacity, capacity};
use crate::input::{self, Model, Scenario, duration_ps};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Base {
    database_pools_fit_capacity: bool,
    database_connection_utilization: String,
    connection_pool_utilization: String,
    worker_utilization: Sustained,
    queue_utilization: Sustained,
    retry_budget_fits_deadline: bool,
    connection_acquisition_fits_timeout: bool,
    latency_below_timeout: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sustained {
    threshold: String,
    sustained_for: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    invariants: Vec<Rule>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    name: String,
    target: String,
    metric: Metric,
    window: String,
    min: Option<String>,
    max: Option<Threshold>,
    percentile: Option<String>,
    min_samples: Option<u64>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Threshold {
    Text(String),
    Count(u64),
}
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Metric {
    Latency,
    SuccessRate,
    Attempts,
    Failures,
}

pub struct Rules {
    pub database: u64,
    pub pool: u64,
    pub worker: (u64, u64),
    pub queue: (u64, u64),
    pub(crate) objectives: Vec<Vec<Objective>>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Objective {
    pub(crate) name: String,
    pub(crate) window: u64,
    pub(crate) need: u64,
    pub(crate) check: Check,
}
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Check {
    Latency(u64, u64),
    Success(u64),
    Attempts(u64),
    Failures(u64),
}

fn percent(s: &str) -> Result<u64, String> {
    let s = s.strip_suffix('%').ok_or("expected percentage with %")?;
    let (a, b) = s.split_once('.').unwrap_or((s, ""));
    if a.is_empty()
        || b.len() > 4
        || !a.bytes().chain(b.bytes()).all(|x| x.is_ascii_digit())
        || s.ends_with('.')
    {
        return Err("invalid percentage".into());
    }
    let v = format!("{a}{b:0<4}")
        .parse::<u64>()
        .map_err(|_| "invalid percentage")?;
    if v > 1_000_000 {
        return Err("percentage must be at most 100%".into());
    }
    Ok(v)
}
fn positive(s: &str) -> Result<u64, String> {
    let d = duration_ps(s)?;
    if d == 0 {
        return Err("expected positive duration".into());
    }
    Ok(d)
}
impl Rules {
    pub(crate) fn has_objectives(&self) -> bool {
        self.objectives.iter().any(|o| !o.is_empty())
    }

    pub fn parse(m: &Model, s: &str) -> Result<Self, String> {
        let b: Base = input::decode(include_str!("../base_invariants.yaml"))?;
        if !(b.database_pools_fit_capacity
            && b.retry_budget_fits_deadline
            && b.connection_acquisition_fits_timeout
            && b.latency_below_timeout)
        {
            return Err("base checks must be enabled".into());
        }
        let mut objectives: Vec<Vec<_>> = m.routes.iter().map(|_| vec![]).collect();
        let mut names = BTreeSet::new();
        for r in input::decode::<File>(s)?.invariants {
            if r.name.is_empty()
                || !r
                    .name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
                || !names.insert(r.name.clone())
            {
                return Err(format!("invalid or duplicate invariant {}", r.name));
            }
            let route = m
                .routes
                .iter()
                .position(|v| v.name == r.target)
                .ok_or_else(|| format!("{} has unknown route {}", r.name, r.target))?;
            let check = match (r.metric, r.max, r.min.as_deref(), r.percentile) {
                (Metric::Latency, Some(Threshold::Text(v)), None, Some(p)) => {
                    let rank = input::timing::decimal(&p, input::RANKS / 100)?;
                    if rank > input::RANKS {
                        return Err("invalid percentile".into());
                    }
                    Check::Latency(rank, positive(&v)?)
                }
                (Metric::SuccessRate, None, Some(v), None) => Check::Success(percent(v)?),
                (Metric::Attempts, Some(Threshold::Count(v)), None, None) => Check::Attempts(v),
                (Metric::Failures, Some(Threshold::Count(v)), None, None) => Check::Failures(v),
                _ => return Err(format!("invalid threshold fields for {}", r.name)),
            };
            let need = r.min_samples.unwrap_or(1);
            if need == 0 {
                return Err("min_samples must be positive".into());
            }
            objectives[route].push(Objective {
                name: r.name,
                window: positive(&r.window)?,
                need,
                check,
            });
        }
        // The paired analysis has a finite amount of work. Process
        // predicates by meaning before using names for display.
        for group in &mut objectives {
            group.sort_by_key(|r| (r.window, r.need, r.check.clone(), r.name.clone()));
        }
        Ok(Self {
            objectives,
            database: percent(&b.database_connection_utilization)?,
            pool: percent(&b.connection_pool_utilization)?,
            worker: (
                percent(&b.worker_utilization.threshold)?,
                positive(&b.worker_utilization.sustained_for)?,
            ),
            queue: (
                percent(&b.queue_utilization.threshold)?,
                positive(&b.queue_utilization.sustained_for)?,
            ),
        })
    }
}
#[derive(Default, Serialize, Deserialize)]
pub struct Findings {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub database_capacity: BTreeMap<String, Capacity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired: Option<Box<crate::paired::Analysis>>,
    pub(crate) objectives: BTreeMap<String, ObjectiveEvidence>,
    pub(crate) gaps: Vec<Gap>,
    pub occurrences: u64,
    pub violations: BTreeMap<String, Finding>,
    pub insufficient: Vec<String>,
    pub inapplicable: Vec<String>,
}
#[derive(Serialize, Deserialize)]
pub struct Finding {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subject: Option<Builtin>,
    pub first_ps: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_end_ps: Option<u64>,
    pub occurrences: u64,
    pub evidence: String,
}
impl Findings {
    pub(crate) fn gap(&mut self, kind: Gap, reason: String) {
        if !self.gaps.contains(&kind) {
            self.gaps.push(kind);
        }
        if !self.insufficient.contains(&reason) {
            self.insufficient.push(reason);
        }
    }

    pub fn check_limit(&self, previous: usize) -> Result<usize, String> {
        let total = previous + self.violations.len();
        if total > 50_000 {
            return Err(
                "over 50000 violation keys. Narrow the model or select one scenario".into(),
            );
        }
        Ok(total)
    }

    // Multiple steps may exercise the same configured edge. Count one
    // exposure per named path, even if it is visited more than once.
    fn configuration_failure(
        &mut self,
        subject: Builtin,
        key: String,
        why: impl FnOnce() -> String,
    ) {
        if !self.violations.contains_key(&key) {
            self.fail(|| subject, key, None, why);
        }
    }

    pub fn fail(
        &mut self,
        subject: impl FnOnce() -> Builtin,
        key: String,
        time: Option<u64>,
        why: impl FnOnce() -> String,
    ) {
        let e = self.violations.entry(key).or_insert_with(|| Finding {
            subject: Some(subject()),
            first_ps: time,
            window_end_ps: None,
            occurrences: 0,
            evidence: why(),
        });
        e.occurrences += 1;
        self.occurrences += 1;
    }
}

// The tightest budget is the one to check. On a tie, an unconditional
// path is stronger evidence than one requiring a probabilistic call.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
struct Budget {
    timeout_ps: u64,
    conditional: bool,
    cancel_ps: u64,
}

struct Reservation<'a> {
    call: &'a input::Call,
    conn: &'a input::Connection,
    before: u64,
    span: u64,
}

impl<'a> Reservation<'a> {
    fn new(call: &'a input::Call, conn: &'a input::Connection, gate: Option<&input::Gate>) -> Self {
        let before = gate.map_or(0, |g| g.budget_before_ps);
        Self {
            call,
            conn,
            before,
            span: before + conn.attempt_budget_ps(),
        }
    }

    fn evidence(&self, budget: Budget, visible: bool, receiver: &input::Route) -> String {
        let deadline = budget.timeout_ps;
        let timeout = self.conn.timeout_ps;
        let n = self.conn.retry.max_attempts;
        let backoff = self.span - self.before - n as u64 * timeout;
        let mut why = String::new();
        if self.call.probability_ppm < 1_000_000 || budget.conditional {
            why.push_str("Conditional path. ");
        }
        why.push_str(&format!(
            "{}ms for prerequisites + {n} x {}ms + {}ms backoff = {}ms. Caller allows {}ms.",
            input::ms(self.before),
            input::ms(timeout),
            input::ms(backoff),
            input::ms(self.span),
            input::ms(deadline)
        ));
        if visible && self.conn.propagate_deadline {
            let last = deadline.saturating_sub(self.span - timeout);
            let (last, deadline) = (input::ms(last), input::ms(deadline));
            why.push_str(&format!(" Forwarding caps the chain at {deadline}ms. If earlier steps use their full budgets, {last}ms remain for the last attempt."));
        }
        let route = &receiver.name;
        if visible {
            why.push_str(&format!(" {route} enforces the deadline."));
        } else if receiver.on_disconnect == input::Disconnect::Continue {
            why.push_str(&format!(" {route} may continue after disconnect."));
        } else if budget.cancel_ps == 0 {
            why.push_str(&format!(" {route} cancels on disconnect."));
        } else {
            why.push_str(&format!(
                " Cancellation reaches {route} {}ms after disconnect.",
                input::ms(budget.cancel_ps)
            ));
        }
        why
    }
}

pub fn static_checks(m: &Model, s: &Scenario) -> Result<Findings, String> {
    let fixed = BTreeMap::new();
    let database_capacity = capacity(m, &fixed, None);
    let mut f = configuration_checks(m, s, &database_capacity)?;
    f.database_capacity = database_capacity;
    Ok(f)
}

// A plan shares the database bounds across all its scenarios. A concrete
// run attaches the bounds to each report, including deployments that fit.
pub(crate) fn configuration_checks<'a>(
    m: &Model,
    s: &Scenario,
    databases: impl IntoIterator<Item = (&'a String, &'a Capacity)>,
) -> Result<Findings, String> {
    let mut f = Findings::default();
    for (name, db) in databases {
        if let Some(evidence) = db.violation() {
            f.fail(
                || {
                    Builtin::Capacity(
                        m.actors
                            .iter()
                            .find(|a| &a.name == name)
                            .unwrap()
                            .id
                            .clone(),
                    )
                },
                format!("database_pools_fit_capacity {name}"),
                None,
                || evidence,
            );
        }
    }
    // Forward visible deadline caps in topological order. MAX denotes no receiver timer.
    let mut budgets: Vec<BTreeMap<(Option<usize>, bool), Budget>> =
        vec![BTreeMap::new(); m.routes.len()];
    let mut limits = vec![BTreeSet::new(); m.routes.len()];
    let mut work = 0;
    let mut charge = |n: usize| -> Result<(), String> {
        work += n;
        if work > 2_000_000 {
            return Err(
                "deadline analysis exceeds 2000000 comparisons. Reduce distinct paths".into(),
            );
        }
        Ok(())
    };
    let mut reachable = BTreeSet::new();
    let mut incoming = vec![0; m.routes.len()];
    for c in s.calls.iter().flatten() {
        incoming[c.target] += 1;
    }
    let mut todo: Vec<usize> = incoming
        .iter()
        .enumerate()
        .filter_map(|(i, &n)| (n == 0).then_some(i))
        .collect();
    for w in &s.workload {
        let visible = m.routes[w.entry].on_disconnect == input::Disconnect::Cancel;
        limits[w.entry].insert((w.timeout_ps.filter(|_| visible).unwrap_or(u64::MAX), false));
        if let Some(t) = w.timeout_ps {
            let incoming = Budget {
                timeout_ps: t,
                conditional: false,
                cancel_ps: 0,
            };
            let client = budgets[w.entry].entry((None, visible)).or_insert(incoming);
            *client = (*client).min(incoming);
        }
    }
    let mut total = 0;
    while let Some(i) = todo.pop() {
        let r = &m.routes[i];
        let caps = std::mem::take(&mut limits[i]);
        if !caps.is_empty() {
            reachable.insert(i);
        }
        for c in &s.calls[i] {
            incoming[c.target] -= 1;
            if incoming[c.target] == 0 {
                todo.push(c.target)
            }
            if !reachable.contains(&i) || c.probability_ppm == 0 {
                continue;
            }
            let conn = &m.actors[r.actor].connections[c.connection];
            // A prerequisite may succeed faster than its reserved timeout.
            for &(cap, conditional) in &caps {
                charge(1)?;
                let budget = if conn.propagate_deadline {
                    conn.timeout_ps.min(cap)
                } else {
                    conn.timeout_ps
                };
                let next = Budget {
                    timeout_ps: budget,
                    conditional: conditional || c.probability_ppm < 1_000_000,
                    cancel_ps: conn.cancel_ps,
                };
                let forwarded = if conn.propagate_deadline {
                    budget
                } else {
                    u64::MAX
                };
                limits[c.target].insert((forwarded, next.conditional));
                let t = budgets[c.target]
                    .entry((Some(i), conn.propagate_deadline))
                    .or_insert(next);
                *t = (*t).min(next);
                // A larger cap can only add evidence if it might
                // remove a dependency on an optional ancestor.
                if budget == conn.timeout_ps && (!conditional || c.probability_ppm < 1_000_000) {
                    break;
                }
            }
            total += 1;
        }
    }
    if total == 0 {
        f.inapplicable
            .push("No downstream calls with pools or attempt budgets".into());
    }
    if !m.actors.iter().any(|a| a.is_database()) {
        f.inapplicable.push("No database connection limit".into());
    }
    if !m
        .actors
        .iter()
        .any(|a| a.queue.capacity > 0 || a.connections.iter().any(|c| c.pool.queue.capacity > 0))
    {
        f.inapplicable.push("No bounded waiting queues".into());
    }
    for i in reachable {
        let r = &m.routes[i];
        // A named path gets one finding. Keep the longest reservation
        // for each target, separating optional calls so they cannot
        // obscure a violation that occurs even without that branch.
        let mut reservations: BTreeMap<_, Reservation<'_>> = BTreeMap::new();
        for (step, c) in s.calls[i].iter().enumerate() {
            if c.probability_ppm == 0 {
                continue;
            }
            let conn = &m.actors[r.actor].connections[c.connection];
            let reservation = Reservation::new(c, conn, s.gates[i].get(step));
            let rank = |r: &Reservation<'_>| r.span;
            let key = (c.target, c.probability_ppm < 1_000_000);
            if reservations
                .get(&key)
                .is_none_or(|prior| rank(prior) < rank(&reservation))
            {
                reservations.insert(key, reservation);
            }
        }
        for reservation in reservations.into_values() {
            let conn = reservation.conn;
            let target = &m.routes[reservation.call.target];
            let dst = &target.name;
            let acquisition = conn.pool.acquire_timeout_ps;
            if conn.pool.queue.capacity > 0 && acquisition > conn.timeout_ps {
                f.configuration_failure(
                    Builtin::Acquisition(r.id.clone(), target.id.clone()),
                    format!("connection_acquisition_fits_timeout {} -> {dst}", r.name),
                    || {
                        format!(
                            "Pool wait {}ms exceeds the {}ms timeout",
                            input::ms(acquisition),
                            input::ms(conn.timeout_ps)
                        )
                    },
                );
            }
            charge(budgets[i].len())?;
            f.check_limit(0)?;
            for (&(src, visible), &budget) in &budgets[i] {
                // A shorter last attempt can still make the caller time out.
                // Compare the nominal chain even when forwarding clips it.
                if reservation.span > budget.timeout_ps {
                    let source = src.map(|j| &m.routes[j]);
                    let src = source.map_or("client", |r| r.name.as_str());
                    f.configuration_failure(
                        Builtin::Budget(
                            source.map(|r| r.id.clone()),
                            r.id.clone(),
                            target.id.clone(),
                        ),
                        format!("retry_budget_fits_deadline {src} -> {} -> {dst}", r.name),
                        || reservation.evidence(budget, visible, r),
                    );
                }
            }
        }
    }
    f.check_limit(0)?;
    Ok(f)
}

#[derive(Default, Serialize, Deserialize)]
pub struct Samples {
    last_ps: u64,
    pending: bool,
    pub count: u64,
    pub failed: u64,
    pub latency: BTreeMap<u64, u64>,
}
impl Samples {
    pub fn record(&mut self, ok: bool, latency_ps: u64) {
        self.count += 1;
        if ok {
            *self.latency.entry(latency_ps).or_default() += 1
        } else {
            self.failed += 1
        }
    }
    pub fn percentile(&self, p: u64) -> Option<u64> {
        self.by_rank(p * (input::RANKS / 100))
    }
    fn by_rank(&self, p: u64) -> Option<u64> {
        let mut rank = ((self.count - self.failed) as u128 * p as u128)
            .div_ceil(input::RANKS as u128)
            .max(1) as u64;
        for (&latency_ps, &n) in &self.latency {
            if rank <= n {
                return Some(latency_ps);
            }
            rank -= n;
        }
        None
    }
}
#[derive(Serialize, Deserialize)]
pub struct Windows {
    buckets: usize,
    slots: Vec<Vec<(Objective, BTreeMap<u64, Samples>)>>,
}
impl Windows {
    pub fn new(r: &Rules) -> Self {
        Self {
            buckets: 0,
            slots: r
                .objectives
                .iter()
                .map(|list| list.iter().cloned().map(|o| (o, BTreeMap::new())).collect())
                .collect(),
        }
    }
    pub fn record(&mut self, route: usize, start: u64, ok: bool, latency_ps: u64) {
        for (rule, w) in &mut self.slots[route] {
            let key = start / rule.window;
            if !w.contains_key(&key) {
                self.buckets += 1;
            }
            let bucket = w.entry(key).or_default();
            bucket.last_ps = bucket.last_ps.max(start + latency_ps);
            bucket.record(ok, latency_ps);
        }
    }
    pub fn over_budget(&self) -> bool {
        self.buckets > 500_000
    }
    pub fn pending(&mut self, route: usize, start: u64) {
        for (rule, w) in &mut self.slots[route] {
            w.entry(start / rule.window).or_default().pending = true;
        }
    }
    pub fn finish(
        self,
        m: &Model,
        until: u64,
        final_frame: bool,
        f: &mut Findings,
        mut decision: impl FnMut(u64),
    ) {
        for (id, slots) in self.slots.into_iter().enumerate() {
            for (r, windows) in slots {
                let key = format!("user.{} {}", r.name, m.routes[id].name);
                let mut results = Vec::with_capacity(windows.len());
                if final_frame && windows.is_empty() {
                    f.insufficient.push(format!("{key} has no observations"));
                }
                for (idx, s) in windows {
                    let start = idx * r.window;
                    if s.pending || (!final_frame && start.saturating_add(r.window) > until) {
                        continue;
                    }
                    // Launch windows are part of the predicate. Each deployment
                    // can drain at a different instant without changing the window.
                    let end = start.saturating_add(r.window);
                    let n = if matches!(r.check, Check::Latency(..)) {
                        s.count - s.failed
                    } else {
                        s.count
                    };
                    let latency_ps = match r.check {
                        Check::Latency(p, _) => s.by_rank(p),
                        _ => None,
                    };
                    let mut observation = WindowEvidence {
                        start_ps: start,
                        end_ps: end,
                        eligible: n,
                        attempts: s.count,
                        failures: s.failed,
                        latency_ps,
                        outcome: Outcome::Insufficient,
                    };
                    if n < r.need {
                        results.push(observation);
                        f.insufficient.push(format!(
                            "{key} at {}ms has {n} eligible samples, needs {}",
                            input::ms(start),
                            r.need
                        ));
                        continue;
                    }
                    let message = match r.check {
                        Check::Latency(p, max) => latency_ps.filter(|v| *v > max).map(|v| {
                            let slow: u64 = s
                                .latency
                                .range((std::ops::Bound::Excluded(max), std::ops::Bound::Unbounded))
                                .map(|(_, n)| *n)
                                .sum();
                            format!(
                                "p{} was {}ms. {slow} of {n} exceeded {}ms",
                                p as f64 / (input::RANKS / 100) as f64,
                                input::ms(v),
                                input::ms(max)
                            )
                        }),
                        Check::Success(min) => ((s.count - s.failed) * 1_000_000 < s.count * min)
                            .then(|| {
                                format!(
                                    "{} of {} failed, minimum success {}%",
                                    s.failed,
                                    s.count,
                                    min as f64 / 10000.0
                                )
                            }),
                        Check::Attempts(max) => {
                            (s.count > max).then(|| format!("{} attempts, limit {max}", s.count))
                        }
                        Check::Failures(max) => {
                            (s.failed > max).then(|| format!("{} failures, limit {max}", s.failed))
                        }
                    };
                    observation.outcome = if message.is_some() {
                        Outcome::Failed
                    } else {
                        Outcome::Passed
                    };
                    results.push(observation);
                    if let Some(msg) = message {
                        let at = s.last_ps.max(end.min(until) - 1);
                        decision(at);
                        let entry = f.violations.entry(key.clone()).or_insert_with(|| Finding {
                            subject: None,
                            first_ps: None,
                            window_end_ps: None,
                            occurrences: 0,
                            evidence: String::new(),
                        });
                        entry.occurrences += 1;
                        f.occurrences += 1;
                        if entry.first_ps.is_none_or(|t| at < t) {
                            entry.first_ps = Some(at);
                            entry.window_end_ps = Some(end);
                            entry.evidence = format!(
                                "{msg} for starts in [{}, {})ms",
                                input::ms(start),
                                input::ms(end)
                            );
                        }
                    }
                }
                f.objectives.insert(
                    r.name.clone(),
                    ObjectiveEvidence {
                        route_id: m.routes[id].id.clone(),
                        key,
                        rule: r,
                        windows: results,
                    },
                );
            }
        }
    }
}
