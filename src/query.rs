//! Selection and aggregation are shared by the human CLI and stdio client.
use crate::{
    input::{Effect, Model, Protocol},
    invariant::{self, Change},
    observation::{self, Bucket, Gauge, Histogram, Observer},
    recording::Reader,
    world,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn metrics() -> Value {
    Value::Array(
        observation::METRICS
            .iter()
            .map(|(name, kind, unit)| {
                let labels: &[&str] = match name.split('.').next().unwrap() {
                    "route" if *name == "route.rps" => &["service", "route", "protocol", "status"],
                    "route" => &["service", "route", "protocol"],
                    "pool" => &["service", "replica", "destination", "protocol"],
                    "replica" | "database" => &["service", "replica"],
                    _ => &[],
                };
                json!({"metric":name,"kind":kind,"unit":unit,"labels":labels})
            })
            .collect(),
    )
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Filter {
    pub metric: String,
    pub service: Option<String>,
    pub route: Option<String>,
    pub status: Option<String>,
    pub replica: Option<usize>,
    pub destination: Option<String>,
    pub protocol: Option<String>,
    pub from_ps: u64,
    pub to_ps: Option<u64>,
    pub bucket_ps: Option<u64>,
}
#[derive(Eq, PartialEq, Ord, PartialOrd, Default)]
struct Key<'a> {
    service: Option<&'a str>,
    route: Option<&'a str>,
    replica: Option<usize>,
    destination: Option<&'a str>,
    protocol: Option<&'a str>,
    status: Option<&'a str>,
}
#[derive(Clone)]
enum Sample {
    Gauge(Gauge),
    Histogram(Histogram),
    Count(u64),
    Rate(u64),
    Ratio(u64, u64),
}
impl Sample {
    fn join(&mut self, other: Self) {
        match (self, other) {
            (Self::Gauge(a), Self::Gauge(b)) => a.join(&b),
            (Self::Histogram(a), Self::Histogram(b)) => {
                for (k, v) in b {
                    *a.entry(k).or_default() += v;
                }
            }
            (Self::Count(a), Self::Count(b)) | (Self::Rate(a), Self::Rate(b)) => *a += b,
            (Self::Ratio(a, b), Self::Ratio(c, d)) => {
                *a += c;
                *b += d;
            }
            _ => unreachable!("metric kind is fixed"),
        }
    }
    fn value(self, dt: u64) -> Value {
        match self {
            Self::Count(count) => json!({"count":count}),
            Self::Rate(count) => {
                json!({"count":count,"rps":count as f64*crate::input::SECOND as f64/dt as f64})
            }
            Self::Ratio(n, d) => {
                json!({"numerator":n,"denominator":d,"ratio":(d>0).then(||n as f64/d as f64)})
            }
            Self::Gauge(g) => {
                json!({"min":g.min,"max":g.max,"sum":g.sum as f64/crate::input::MS as f64,"utilization":(g.capacity_area>0).then(||g.sum as f64/g.capacity_area as f64),"last":g.last,"mean":g.sum as f64/g.duration_ps as f64,
                "capacity":g.capacity,"first_peak_ps":g.first_peak_ps,"at_capacity_ps":g.at_capacity_ps,"first_at_capacity_ps":g.first_at_capacity_ps,
                "episodes":g.episodes,"transition_peak":g.transition_peak,"first_touch_ps":g.first_touch_ps})
            }
            Self::Histogram(h) => {
                let count: u64 = h.values().sum();
                let p = |permille: u64| {
                    let mut rank = (permille * count).div_ceil(1000);
                    h.iter().find_map(|(&k, &n)| {
                        rank = rank.saturating_sub(n);
                        (rank == 0).then(|| crate::api::display_time(k))
                    })
                };
                json!({"count":count,"p50":p(500),"p90":p(900),"p95":p(950),"p99":p(990),"p999":p(999),"max":p(1000),"histogram":h.iter().map(|(k,v)|(crate::api::display_time(*k).to_string(),*v)).collect::<BTreeMap<_,_>>()})
            }
        }
    }
}
const ERRORS: &[&str] = &[
    "timeout",
    "cancelled",
    "downstream",
    "unavailable",
    "queue_full",
    "acquire_timeout",
    "pool_full",
];
fn matches(f: &Option<String>, actual: Option<&str>) -> bool {
    f.as_deref().is_none_or(|v| Some(v) == actual)
}
impl Filter {
    fn select<'a>(
        &'a self,
        m: &'a Model,
        b: Bucket,
        acc: &mut BTreeMap<Key<'a>, Sample>,
    ) -> Result<(), String> {
        use Sample::*;
        let mut add = |k: Key<'a>, s: Sample| {
            if matches(&self.service, k.service)
                && matches(&self.route, k.route)
                && matches(&self.destination, k.destination)
                && matches(&self.protocol, k.protocol)
                && matches(&self.status, k.status)
                && self.replica.is_none_or(|i| Some(i) == k.replica)
            {
                match acc.entry(k) {
                    std::collections::btree_map::Entry::Occupied(mut a) => a.get_mut().join(s),
                    std::collections::btree_map::Entry::Vacant(a) => {
                        a.insert(s);
                    }
                }
            }
        };
        let name = self.metric.as_str();
        let global = Key::default();
        match name {
            "simulation.live_operations" => add(global, Gauge(b.live)),
            "simulation.requests" => add(global, Count(b.requests)),
            "simulation.failed_requests" => add(global, Count(b.failed)),
            "simulation.fanout" => add(global, Ratio(b.initial - b.requests, b.requests)),
            "invariant.violations" => add(global, Count(b.violations)),
            _ if name.starts_with("route.") => {
                for (route, r) in m.routes.iter().zip(b.routes) {
                    let service = &m.actors[route.actor].name;
                    if !matches(&self.route, Some(&route.name))
                        || !matches(&self.service, Some(service))
                    {
                        continue;
                    }
                    let http = route.protocol() == Protocol::Http1;
                    let key = |status| Key {
                        service: Some(service),
                        route: Some(route.name.as_str()),
                        protocol: Some(observation::protocol(route.protocol())),
                        status,
                        ..Default::default()
                    };
                    let v = match name {
                        "route.started" => Count(r.started),
                        "route.latency_ms" => Histogram(r.latency),
                        "route.retries" => Count(r.retries),
                        "route.detached" => Count(r.detached),
                        "route.detached_ms" => Histogram(r.detached_ps),
                        "route.backoff_ms" => Histogram(r.backoff),
                        "route.amplification" => Ratio(r.started, r.started - r.retries),
                        "route.rps" => {
                            if self.status.as_deref() == Some("failed") {
                                let n = r
                                    .outcomes
                                    .iter()
                                    .filter(|(k, _)| !matches!(k.as_str(), "ok" | "2xx" | "3xx"))
                                    .map(|(_, n)| *n)
                                    .sum();
                                add(key(Some("failed")), Rate(n));
                            } else {
                                let classes: &[&str] = if http {
                                    &["2xx", "3xx", "4xx", "5xx"]
                                } else {
                                    &["ok", "connection_limit"]
                                };
                                for &status in classes.iter().chain(ERRORS) {
                                    add(
                                        key(Some(status)),
                                        Rate(r.outcomes.get(status).copied().unwrap_or_default()),
                                    );
                                }
                            }
                            continue;
                        }
                        _ => return Err("unknown metric".into()),
                    };
                    add(key(None), v);
                }
            }
            _ => {
                let mut rows = b.replicas.into_iter();
                for a in &m.actors {
                    for i in 0..a.replicas {
                        let r = rows.next().ok_or("damaged replica data")?;
                        if !matches(&self.service, Some(&a.name))
                            || self.replica.is_some_and(|n| i != n)
                        {
                            continue;
                        }
                        let k = Key {
                            service: Some(&a.name),
                            replica: Some(i),
                            ..Default::default()
                        };
                        if name.starts_with("pool.") {
                            for (c, p) in a.connections.iter().zip(r.pools) {
                                let key = Key {
                                    destination: Some(&m.actors[c.target].name),
                                    protocol: Some(observation::protocol(c.protocol)),
                                    ..k
                                };
                                let v = match name {
                                    "pool.open_connections" => Gauge(p.open),
                                    "pool.busy" => Gauge(p.busy),
                                    "pool.idle" => Gauge(p.idle),
                                    "pool.waiting" => Gauge(p.waiting),
                                    "pool.acquire_ms" => Histogram(p.acquire),
                                    "pool.opened" => Count(p.opened),
                                    "pool.reused" => Count(p.reused),
                                    "pool.retired" => Count(p.retired),
                                    "pool.warm_failures" => Count(p.warm_failures),
                                    _ => return Err("unknown pool metric".into()),
                                };
                                add(key, v);
                            }
                        } else {
                            let v = match name {
                                "replica.inflight" => Gauge(r.busy),
                                "replica.queued" => Gauge(r.queued),
                                "replica.available" => Gauge(r.available),
                                "replica.workers" => Gauge(r.workers),
                                "replica.admitted" => Count(r.admitted),
                                "database.open_connections" if a.is_database() => Gauge(r.open),
                                "database.refused" if a.is_database() => Count(r.refused),
                                _ => continue,
                            };
                            add(k, v);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub fn bounds(r: &Reader, from: u64, to: Option<u64>) -> Result<u64, String> {
    let end = to.unwrap_or(r.meta.end_ps);
    if end <= from || end > r.meta.end_ps {
        return Err(format!(
            "invalid time range. Use [from,to) within 0..{}ms",
            crate::api::display_time(r.meta.end_ps)
        ));
    }
    Ok(end)
}
pub fn series(r: &Reader, f: &Filter) -> Result<Value, String> {
    if !observation::METRICS
        .iter()
        .any(|(id, _, _)| *id == f.metric)
    {
        return Err("unknown metric. Run rlab metrics".into());
    }
    let from = f.from_ps;
    let to = bounds(r, from, f.to_ps)?;
    let base = r.meta.bucket_ps;
    let width = f.bucket_ps.unwrap_or(base);
    if width == 0 || (to - from).div_ceil(width) > 100_000 {
        return Err("use a positive bucket with at most 100000 intervals".into());
    }
    let stored = from.is_multiple_of(base)
        && (to.is_multiple_of(base) || to == r.meta.end_ps)
        && width.is_multiple_of(base);
    let scope = crate::api::recording_scope(r)?;
    let mut points = vec![];
    let mut acc = BTreeMap::new();
    let mut start = from;
    let decisions = if f.metric == "invariant.violations" {
        r.decisions()?
    } else {
        BTreeMap::new()
    };
    let mut visit = |mut b: Bucket| -> Result<(), String> {
        b.violations += decisions.range(b.start..b.end).map(|(_, n)| n).sum::<u64>();
        let end = b.end;
        f.select(&r.model, b, &mut acc)?;
        if acc.is_empty() {
            return Err("no matching metric series. Check labels".into());
        }
        if end == to || end - start >= width {
            // Validate selectors before dropping excluded routes. A valid
            // query can have no points because its traffic was omitted.
            if let Some(scope) = &scope {
                acc.retain(|k, _| {
                    k.route
                        .is_none_or(|name| !scope.omitted_names.contains(name))
                });
            }
            if points.len() + acc.len() > 100_000 {
                return Err("over 100000 points. Narrow the query".into());
            }
            for (k, v) in std::mem::take(&mut acc) {
                let mut row = v.value(end - start);
                row["metric"] = json!(f.metric);
                row["start_ps"] = json!(start);
                row["end_ps"] = json!(end);
                row["duration_ps"] = json!(end - start);
                for (n, v) in [
                    ("service", k.service),
                    ("destination", k.destination),
                    ("protocol", k.protocol),
                    ("route", k.route),
                    ("status", k.status),
                ] {
                    if let Some(v) = v {
                        row[n] = json!(v);
                    }
                }
                if let Some(i) = k.replica {
                    row["replica"] = json!(i);
                }
                points.push(row);
            }
            start = end;
        }
        Ok(())
    };
    if stored {
        r.buckets(from, to, &mut visit)?;
    } else {
        let k = r.checkpoint(from)?;
        let mut obs = Observer::new(&r.model, k.now, width, false, false)?;
        obs.begin_at_ps = Some(from);
        world::execute(
            &r.model,
            r.scenario(),
            &r.rules,
            Some(to - 1),
            Some(k),
            Some(&mut obs),
            |k, o| {
                let o = o.unwrap();
                if k.now == from && o.bucket.start < from {
                    o.rotate(&r.model);
                }
                if k.now >= from && k.now - o.bucket.start >= width {
                    visit(o.rotate(&r.model))?;
                }
                Ok(())
            },
        )?;
        visit(obs.bucket)?;
    }
    Ok(crate::api::scoped(
        json!({"metric":f.metric,"bucket_ps":width,"source":if stored{"recording"}else{"replay"},"points":points}),
        scope,
    ))
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Events {
    root: Option<u64>,
    failures_only: bool,
    from_ps: u64,
    to_ps: Option<u64>,
    kind: Option<String>,
    target: Option<String>,
    limit: Option<usize>,
    offset: usize,
}

fn is_failure(kind: &str) -> bool {
    ERRORS.contains(&kind) || matches!(kind, "connection_limit" | "4xx" | "5xx")
}

pub fn events(r: &Reader, f: &Events) -> Result<Value, String> {
    if let Some(kind) = f.kind.as_deref()
        && !ERRORS.contains(&kind)
        && !matches!(
            kind,
            "start"
                | "retry"
                | "released"
                | "detached"
                | "ok"
                | "2xx"
                | "3xx"
                | "4xx"
                | "5xx"
                | "connection_limit"
        )
    {
        return Err(format!("unknown event kind {kind}"));
    }
    if f.target
        .as_ref()
        .is_some_and(|target| !r.model.routes.iter().any(|route| route.name == *target))
    {
        return Err("unknown event target route".into());
    }
    let limit = f.limit.unwrap_or(1000);
    if !(1..=10000).contains(&limit) {
        return Err("limit must be 1..10000".into());
    }
    let mut rows = vec![];
    let mut n = 0;
    let mut more = false;
    r.events(f.from_ps, bounds(r, f.from_ps, f.to_ps)?, |e| {
        if (!f.failures_only || is_failure(&e.kind))
            && f.root.is_none_or(|id| e.root == Some(id))
            && matches(&f.kind, Some(&e.kind))
            && matches(&f.target, Some(&e.target))
        {
            if rows.len() == limit {
                more = true;
                return false;
            }
            if n >= f.offset {
                rows.push(e);
            }
            n += 1;
        }
        true
    })?;
    Ok(crate::api::scoped(
        json!({"events":rows,"next_offset":more.then_some(n)}),
        crate::api::recording_scope(r)?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    logical_operation: String,
    kind: Option<String>,
}

pub fn inspect_request(
    r: &Reader,
    anchor: Anchor,
    tick: impl Fn(u64) -> Result<(), String>,
) -> Result<Value, String> {
    let period = r.meta.checkpoint_ps;
    let mut matched = None;
    r.events(0, r.meta.end_ps, |e| {
        if e.logical_operation == anchor.logical_operation && matches(&anchor.kind, Some(&e.kind)) {
            matched = Some(e);
            return false;
        }
        true
    })?;
    let event = matched.ok_or("logical operation is absent from the recording")?;
    let count = event.count;
    let root = event.root.ok_or("aggregate has no request identity")?;
    let mut state = r.checkpoint(event.tick_ps)?;
    if !state.precedes_request(root) {
        // Root serials increase monotonically. Search checkpoint numbers,
        // keeping the latest state before launch. Pre-roll is storage
        // overhead and does not count against the request lifetime.
        let mut lo = 0;
        let mut hi = state.now / period;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let probe = r.checkpoint(mid * period)?;
            if probe.precedes_request(root) {
                state = probe;
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if !state.precedes_request(root) {
            return Err("recording lacks a checkpoint before launch".into());
        }
    }
    let from = state.now;
    let until = r.meta.end_ps;
    let mut obs = Observer::new(&r.model, from, until - from, true, true)?;
    obs.trace = Some(observation::Trace::new(root));
    world::execute(
        &r.model,
        r.scenario(),
        &r.rules,
        Some(until - 1),
        Some(state),
        Some(&mut obs),
        |kernel, _| tick(kernel.now),
    )?;
    let trace = obs.trace.unwrap();
    if !trace.complete() {
        return Err("recorded request never completed".into());
    }
    if !obs.events.iter().any(|e| {
        e.logical_operation == event.logical_operation
            && e.kind == event.kind
            && e.tick_ps == event.tick_ps
            && e.root == Some(root)
    }) {
        return Err("replayed request does not match the recorded anchor".into());
    }
    Ok(json!({
        "group_count": count, "from_ps": obs.events[0].tick_ps, "to_ps": obs.bucket.end,
        "events": obs.events, "requests": trace.requests
    }))
}

// Compare the selected, executable scenario. Stream and call IDs survive
// edits to labels and declaration order. Gate targets use these same IDs,
// never the temporary offsets assigned while compiling the DAG.
fn workload(reader: &Reader) -> impl PartialEq + '_ {
    let model = &reader.model;
    let s = reader.scenario();
    // A call ID alone cannot make an HTTP response and a PostgreSQL
    // operation interchangeable. Use the same receiver check as live fits.
    let route = |i: usize| (&model.routes[i].id, model.routes[i].protocol());
    let streams = s
        .workload
        .iter()
        .map(|w| {
            (
                &w.id,
                (
                    route(w.entry),
                    &w.rps,
                    w.window_ps,
                    w.timeout_ps,
                    w.start_ps,
                    w.end_ps,
                ),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut active = vec![false; model.actors.len()];
    for w in &s.workload {
        active[model.routes[w.entry].actor] = true;
    }
    let mut calls = BTreeMap::new();
    for (i, steps) in s.calls.iter().enumerate() {
        let ids = &s.call_ids[i];
        for (j, step) in steps.iter().enumerate() {
            active[model.routes[step.target].actor] = true;
            let mut unlocks = Vec::new();
            if let Some(gate) = s.gates[i].get(j) {
                unlocks.extend(gate.unlocks.iter().map(|&dst| &ids[dst]));
                unlocks.sort_unstable();
            }
            calls.insert(
                (route(i), &ids[j]),
                (
                    route(step.target),
                    step.count,
                    step.probability_ppm,
                    unlocks,
                ),
            );
        }
    }
    // An unreachable route runs no work. A pool minimum can still open
    // sessions to its actor and observe an outage even without a request.
    let mut warm = vec![false; model.actors.len()];
    for c in model.actors.iter().flat_map(|a| &a.connections) {
        warm[c.target] |= c.pool.min_size > 0;
    }
    let mut events = s
        .comparison_events()
        .filter(|e| {
            active[e.actor] || (warm[e.actor] && matches!(e.effect, Effect::UnavailableReplicas(_)))
        })
        .map(|e| (&model.actors[e.actor].id, e.start_ps, e.end_ps, e.effect))
        .collect::<Vec<_>>();
    events.sort_unstable();
    (s.seed, s.duration_ps, streams, calls, events)
}

fn predicates(reader: &Reader) -> impl PartialEq + '_ {
    let mut result = Vec::new();
    for (i, rules) in reader.rules.objectives.iter().enumerate() {
        for r in rules {
            result.push((&reader.model.routes[i].id, r.window, r.need, &r.check));
        }
    }
    result.sort_unstable();
    result
}

// A rule can fail in both reports and still trade a failing window
// for a different one. Keep both transitions alongside the aggregate.
fn window_changes(
    left: &world::Report,
    right: &world::Report,
    checks: &[invariant::Comparison],
) -> Vec<Value> {
    use invariant::Outcome::{Failed, Passed};
    let old = left
        .findings
        .objectives
        .values()
        .map(|o| (o.key.as_str(), o))
        .collect::<BTreeMap<_, _>>();
    let new = right
        .findings
        .objectives
        .values()
        .map(|o| (o.key.as_str(), o))
        .collect::<BTreeMap<_, _>>();
    let mut changes = vec![];
    for pair in checks {
        let Some((before, after)) = pair
            .before_key
            .as_deref()
            .and_then(|k| old.get(k))
            .zip(pair.after_key.as_deref().and_then(|k| new.get(k)))
        else {
            continue;
        };
        if before.definition() != after.definition() {
            continue;
        }
        let gap_before = left
            .findings
            .gaps
            .iter()
            .any(|g| g.applies_to(&before.route_id));
        let gap_after = right
            .findings
            .gaps
            .iter()
            .any(|g| g.applies_to(&after.route_id));
        for w in &after.windows {
            let Ok(i) = before
                .windows
                .binary_search_by_key(&w.start_ps, |x| x.start_ps)
            else {
                continue;
            };
            let b = &before.windows[i];
            if b.end_ps != w.end_ps {
                continue;
            }
            let change = match (b.outcome, w.outcome) {
                (Passed, Failed) if !gap_before => Change::Introduced,
                (Failed, Passed) if !gap_after => Change::Resolved,
                _ => continue,
            };
            changes.push(json!({"key":pair.key,"start_ps":w.start_ps,"end_ps":w.end_ps,"change":change,"before":b,"after":w}));
        }
    }
    changes
}

pub fn compare(a: &Reader, b: &Reader) -> Result<Value, String> {
    let mut left = a.report()?;
    let mut right = b.report()?;
    let diff = |a: u64, b: u64| json!({"before":a,"after":b,"delta":b as i64-a as i64});
    let mut routes = BTreeMap::new();
    fn names(m: &Model) -> BTreeMap<&str, &str> {
        m.routes
            .iter()
            .map(|r| (r.id.as_str(), r.name.as_str()))
            .collect()
    }
    let old = names(&a.model);
    let new = names(&b.model);
    for (id, name) in &new {
        if let Some(previous) = old.get(id)
            && let Some(l) = left.routes.get(*previous)
            && let Some(r) = right.routes.get(*name)
        {
            let row = json!({
                "route_id": id, "before_name":previous, "after_name":name,
                "attempts": diff(l.attempts,r.attempts),
                "failures": diff(l.failures,r.failures),
                "p99_ps": match (l.p99_ps,r.p99_ps) {
                    (Some(p),Some(q)) => diff(p,q),
                    _ => json!({"before":l.p99_ps,"after":r.p99_ps})
                }
            });
            routes.insert(name, row);
        }
    }
    let route_diff = |old: &BTreeMap<&str, &str>, new: &BTreeMap<&str, &str>| {
        new.iter()
            .filter(|(id, _)| !old.contains_key(*id))
            .map(|(_, name)| name.to_string())
            .collect::<Vec<_>>()
    };
    let same_fit = left
        .calibration
        .as_ref()
        .and_then(|e| e.selected_fit())
        .zip(right.calibration.as_ref().and_then(|e| e.selected_fit()))
        .is_some_and(|(a, b)| a == b);
    let same_workload =
        workload(a) == workload(b) && crate::paired::same_arrivals(a.scenario(), b.scenario());
    let same_rules = predicates(a) == predicates(b);
    let omitted_before = left.calibration.as_ref().map(|e| e.omitted_routes());
    let omitted_after = right.calibration.as_ref().map(|e| e.omitted_routes());
    let same_scope = omitted_before == omitted_after;
    let aligned = same_fit && same_workload && same_scope;
    // Use this pair of recordings, regardless of which baseline was
    // pinned when either study ran.
    let matched_roots = if aligned {
        left.root_failures = a.failed_roots()?;
        right.root_failures = b.failed_roots()?;
        crate::paired::differences(&left, &right)
    } else {
        None
    };
    let checks = invariant::compare(
        (&a.model, a.scenario(), &left),
        (&b.model, b.scenario(), &right),
        aligned,
    );
    let windows = if aligned {
        window_changes(&left, &right, &checks)
    } else {
        vec![]
    };
    Ok(json!({
        "matched":aligned&&same_rules,
        "new_failures":matched_roots.as_ref().map(|r|r.0),
        "recoveries":matched_roots.as_ref().map(|r|r.1),
        "first_new_failure":matched_roots.as_ref().and_then(|r|r.2.as_ref()),
        "first_recovery":matched_roots.as_ref().and_then(|r|r.3.as_ref()),
        "window_changes":windows,
        "same_scope":same_scope,
        "omitted_routes":{"before":omitted_before,"after":omitted_after},
        "qualification":if !same_scope {"Different simulated routes"} else if !same_workload {"Different traffic or events"}else if !same_fit {"Different fitted timings"}else if !same_rules {"Different objectives"}else{"Same traffic, timing model and objectives"},
        "before":a.meta,"after":b.meta,"same_workload":same_workload,"same_fit":same_fit,
        "added_routes":route_diff(&old,&new),"removed_routes":route_diff(&new,&old),
        "insufficient":{"before":left.findings.insufficient,"after":right.findings.insufficient},
        "same_rules":same_rules,"requests":diff(left.requests,right.requests),"failed_requests":diff(left.failed_requests,right.failed_requests),
        "introduced":invariant::changes(&checks,Change::Introduced),
        "resolved":invariant::changes(&checks,Change::Resolved),
        "checks": checks, "routes":routes
    }))
}
