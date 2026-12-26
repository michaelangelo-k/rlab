//! Selection and aggregation are shared by the human CLI and stdio client.
use crate::{
    input::{self, Model, Protocol},
    observation::{self, Bucket, Gauge, Histogram, Observer},
    recording::{Mode, Reader},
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
    pub from_ms: u64,
    pub to_ms: Option<u64>,
    pub bucket_ms: Option<u64>,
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
            Self::Rate(count) => json!({"count":count,"rps":count as f64*1000./dt as f64}),
            Self::Ratio(n, d) => {
                json!({"numerator":n,"denominator":d,"ratio":(d>0).then(||n as f64/d as f64)})
            }
            Self::Gauge(g) => {
                json!({"min":g.min,"max":g.max,"sum":g.sum,"last":g.last,"mean":g.sum as f64/g.ticks as f64,
                "capacity":g.capacity,"first_peak_ms":g.first_peak_ms,"at_capacity_ms":g.at_capacity_ms,"first_at_capacity_ms":g.first_at_capacity_ms,
                "episodes":g.episodes,"transition_peak":g.transition_peak,"first_touch_ms":g.first_touch_ms})
            }
            Self::Histogram(h) => {
                let count: u64 = h.values().sum();
                let p = |permille: u64| {
                    let mut rank = (permille * count).div_ceil(1000);
                    h.iter().find_map(|(&k, &n)| {
                        rank = rank.saturating_sub(n);
                        (rank == 0).then_some(k)
                    })
                };
                json!({"count":count,"p50":p(500),"p90":p(900),"p95":p(950),"p99":p(990),"p999":p(999),"max":p(1000),"histogram":h})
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
                        "route.detached_ms" => Histogram(r.detached_ms),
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
    let end = to.unwrap_or(r.meta.end_ms);
    if end <= from || end > r.meta.end_ms {
        return Err(format!(
            "invalid time range. Use [from,to) within 0..{}ms",
            r.meta.end_ms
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
    let from = f.from_ms;
    let to = bounds(r, from, f.to_ms)?;
    let base = r.meta.bucket_ms;
    let width = f.bucket_ms.unwrap_or(base);
    if width == 0 || (to - from).div_ceil(width) > 100_000 {
        return Err("use a positive bucket with at most 100000 intervals".into());
    }
    let stored = from.is_multiple_of(base)
        && (to.is_multiple_of(base) || to == r.meta.end_ms)
        && width.is_multiple_of(base);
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
            if points.len() + acc.len() > 100_000 {
                return Err("over 100000 points. Narrow the query".into());
            }
            for (k, v) in std::mem::take(&mut acc) {
                let mut row = v.value(end - start);
                row["metric"] = json!(f.metric);
                row["start_ms"] = json!(start);
                row["end_ms"] = json!(end);
                row["duration_ms"] = json!(end - start);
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
        if r.meta.mode == Mode::Metrics {
            return Err("metrics-only recording requires aligned, whole stored buckets".into());
        }
        let k = r.checkpoint(from)?;
        let mut obs = Observer::new(&r.model, k.now, width, false, false)?;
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
    Ok(
        json!({"metric":f.metric,"bucket_ms":width,"source":if stored{"recording"}else{"replay"},"points":points}),
    )
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Events {
    root: Option<u64>,
    failures_only: bool,
    from_ms: u64,
    to_ms: Option<u64>,
    kind: Option<String>,
    target: Option<String>,
    limit: Option<usize>,
    offset: usize,
}

fn is_failure(kind: &str) -> bool {
    ERRORS.contains(&kind) || matches!(kind, "connection_limit" | "4xx" | "5xx")
}

pub fn events(r: &Reader, f: &Events) -> Result<Value, String> {
    if f.root.is_some() && r.meta.mode != Mode::Detailed {
        return Err("filtering by root requires --mode detailed".into());
    }
    if let Some(kind) = f.kind.as_deref() {
        if !ERRORS.contains(&kind)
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
        if matches!(kind, "start" | "ok" | "2xx" | "3xx") && r.meta.mode != Mode::Detailed {
            return Err("individual starts and successes require --mode detailed".into());
        }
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
    r.events(f.from_ms, bounds(r, f.from_ms, f.to_ms)?, |e| {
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
    Ok(json!({"events":rows,"next_offset":more.then_some(n)}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    tick_ms: u64,
    root: u64,
    operation: u64,
    target: String,
    kind: String,
}

impl Anchor {
    fn matches(&self, e: &observation::Event) -> bool {
        e.tick_ms == self.tick_ms
            && e.root == Some(self.root)
            && e.operation == Some(self.operation)
            && e.target == self.target
            && e.kind == self.kind
    }
}

pub fn inspect_request(
    r: &Reader,
    anchor: Anchor,
    tick: impl Fn(u64) -> Result<(), String>,
) -> Result<Value, String> {
    const MAX_TICKS: u64 = 10_000;
    const MAX_CHECKPOINTS: usize = 64;
    let period = r
        .meta
        .checkpoint_ms
        .ok_or("request inspection requires checkpoints")?;
    if anchor.tick_ms >= r.meta.end_ms {
        return Err("anchor outside the recording".into());
    }
    if !is_failure(&anchor.kind) {
        return Err("request anchor must be a failure".into());
    }
    // A grouped row identifies exactly its first member. Validate all five
    // fields together before replay so a sibling cannot stand in for it.
    let mut group = None;
    r.events(anchor.tick_ms, anchor.tick_ms + 1, |e| {
        if anchor.matches(&e) {
            group = Some(e.count);
            return false;
        }
        true
    })?;
    let count = group.ok_or("anchor does not match a recorded event")?;

    // Checkpoints hold state immediately before their tick. The checkpoint
    // containing the failure may already be partway through this request.
    let mut state = r.checkpoint(anchor.tick_ms)?;
    let mut reads = 1;
    while !state.precedes_request(anchor.root) {
        if reads >= MAX_CHECKPOINTS || state.now == 0 {
            return Err("request start unavailable within 64 checkpoints".into());
        }
        let earlier = state.now - period;
        if anchor.tick_ms - earlier >= MAX_TICKS {
            return Err("request inspection exceeds 10000 ticks".into());
        }
        state = r.checkpoint(earlier)?;
        reads += 1;
    }
    let from = state.now;
    if anchor.tick_ms - from >= MAX_TICKS {
        return Err("request inspection exceeds 10000 ticks".into());
    }
    let until = r.meta.end_ms.min(from.saturating_add(MAX_TICKS));
    let mut obs = Observer::new(&r.model, from, until - from, true, true)?;
    obs.trace = Some(observation::Trace::new(anchor.root));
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
        return Err("request incomplete within 10000 replay ticks".into());
    }
    if !obs.events.iter().any(|e| anchor.matches(e)) {
        return Err("replayed request does not match the recorded anchor".into());
    }
    Ok(json!({
        "group_count": count, "from_ms": from, "to_ms": obs.bucket.end,
        "events": obs.events, "requests": trace.requests
    }))
}

// Compare compiled scenario documents. Sort named declarations only.
// Stream and call order affect the sequence of random draws.
fn canonical_workload(text: &str) -> Result<serde_yaml_ng::Value, String> {
    use serde_yaml_ng::Value;
    fn default_list(parent: &mut Value, field: &str) {
        if let Some(fields) = parent.as_mapping_mut() {
            fields
                .entry(field.into())
                .or_insert_with(|| Value::Sequence(vec![]));
        }
    }
    fn sorted<'a>(parent: &'a mut Value, field: &str, by: &str) -> &'a mut [Value] {
        let Some(Value::Sequence(items)) = parent.get_mut(field) else {
            return &mut [];
        };
        items.sort_unstable_by(|a, b| a[by].as_str().cmp(&b[by].as_str()));
        items
    }
    let mut doc: Value = input::decode(text)?;
    for scenario in sorted(&mut doc, "scenarios", "name") {
        default_list(scenario, "journeys");
        for journey in sorted(scenario, "journeys", "entry") {
            default_list(journey, "calls");
        }
        if let Some(Value::Sequence(streams)) = scenario.get_mut("workload") {
            for stream in streams {
                sorted(&mut stream["rps"], "points", "percentile");
            }
        }
    }
    Ok(doc)
}

pub fn compare(a: &Reader, b: &Reader) -> Result<Value, String> {
    let left = a.report()?;
    let right = b.report()?;
    let diff = |a: u64, b: u64| json!({"before":a,"after":b,"delta":b as i64-a as i64});
    let mut routes = BTreeMap::new();
    for (name, r) in &right.routes {
        if let Some(l) = left.routes.get(name) {
            let row = json!({
                "attempts": diff(l.attempts,r.attempts),
                "failures": diff(l.failures,r.failures),
                "p99_ms": match (l.p99_ms,r.p99_ms) {
                    (Some(p),Some(q)) => diff(p,q),
                    _ => json!({"before":l.p99_ms,"after":r.p99_ms})
                }
            });
            routes.insert(name, row);
        }
    }
    let changes = |old: &world::Report, new: &world::Report| {
        new.findings
            .violations
            .keys()
            .filter(|k| old.findings.supports_absence(k))
            .cloned()
            .collect::<Vec<_>>()
    };
    let route_diff = |old: &world::Report, new: &world::Report| {
        new.routes
            .keys()
            .filter(|k| !old.routes.contains_key(*k))
            .cloned()
            .collect::<Vec<_>>()
    };
    // Both archives already compiled. Most comparisons vary only the scene.
    let same_fit = left.calibration.as_ref().and_then(|e| e.selected_fit())
        == right.calibration.as_ref().and_then(|e| e.selected_fit());
    let same_workload = a.meta.scenario == b.meta.scenario
        && a.meta.seed == b.meta.seed
        && (a.inputs.scenarios == b.inputs.scenarios
            || canonical_workload(&a.inputs.scenarios)?
                == canonical_workload(&b.inputs.scenarios)?);
    let same_rules = a.inputs.invariants == b.inputs.invariants
        || input::decode::<Value>(&a.inputs.invariants)?
            == input::decode::<Value>(&b.inputs.invariants)?;
    Ok(
        json!({"before":a.meta,"after":b.meta,"same_workload":same_workload,"same_fit":same_fit,
        "added_routes":route_diff(&left,&right),"removed_routes":route_diff(&right,&left),
        "insufficient":{"before":left.findings.insufficient,"after":right.findings.insufficient},
        "same_rules":same_rules,"requests":diff(left.requests,right.requests),"failed_requests":diff(left.failed_requests,right.failed_requests),
        "introduced":changes(&left,&right),"resolved":changes(&right,&left),"routes":routes}),
    )
}
