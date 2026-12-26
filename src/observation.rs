//! Observations depend only on public model identities and transitions.
//! They never feed back into scheduling, RNG draws or admission decisions.
use crate::input::{Model, Protocol};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const METRICS: &[(&str, &str, &str)] = &[
    ("simulation.live_operations", "gauge", "operations"),
    ("simulation.requests", "counter", "requests"),
    ("simulation.failed_requests", "counter", "requests"),
    (
        "simulation.fanout",
        "ratio",
        "initial operations per ingress",
    ),
    ("invariant.violations", "counter", "occurrences"),
    ("route.rps", "rate", "outcomes/s"),
    ("route.started", "counter", "attempts"),
    ("route.latency_ms", "histogram", "ms"),
    ("route.retries", "counter", "attempts"),
    ("route.amplification", "ratio", "attempts per initial call"),
    ("route.backoff_ms", "histogram", "ms"),
    ("route.detached", "counter", "attempts"),
    ("route.detached_ms", "histogram", "ms"),
    ("replica.inflight", "gauge", "workers"),
    ("replica.workers", "gauge", "workers"),
    ("replica.queued", "gauge", "requests"),
    ("replica.admitted", "counter", "requests"),
    ("replica.available", "gauge", "boolean"),
    ("database.open_connections", "gauge", "sessions"),
    ("database.refused", "counter", "sessions"),
    ("pool.open_connections", "gauge", "sessions"),
    ("pool.busy", "gauge", "leases"),
    ("pool.idle", "gauge", "sessions"),
    ("pool.waiting", "gauge", "requests"),
    ("pool.acquire_ms", "histogram", "ms"),
    ("pool.opened", "counter", "sessions"),
    ("pool.reused", "counter", "sessions"),
    ("pool.retired", "counter", "sessions"),
    ("pool.warm_failures", "counter", "opens"),
];

#[derive(Default, Serialize, Deserialize, Clone)]
pub struct Gauge {
    pub min: u64,
    pub max: u64,
    pub last: u64,
    pub sum: u64,
    pub ticks: u64,
    pub at_capacity_ms: u64,
    pub first_at_capacity_ms: Option<u64>,
    pub first_peak_ms: u64,
    pub episodes: u64,
    pub first_full: bool,
    pub last_full: bool,
    pub transition_peak: Option<u64>,
    pub first_touch_ms: Option<u64>,
    pub capacity: Option<u64>,
}
impl Gauge {
    // A grant can be returned within this very millisecond. Record touches
    // separately so they do not invent a millisecond of occupancy.
    pub fn touch(&mut self, now: u64, value: usize, cap: usize) {
        let n = value as u64;
        self.transition_peak = Some(self.transition_peak.unwrap_or(0).max(n));
        if cap > 0 && value >= cap {
            self.first_touch_ms.get_or_insert(now);
        }
    }
    pub fn sample(&mut self, now: u64, value: usize, cap: Option<usize>) {
        let n = value as u64;
        let full = cap.is_some_and(|c| c > 0 && value >= c);
        if self.ticks == 0 {
            self.first_full = full;
            self.min = n;
            self.capacity = cap.map(|c| c as u64);
        } else if self.capacity != cap.map(|c| c as u64) {
            self.capacity = None;
        }
        if self.ticks == 0 || n > self.max {
            self.first_peak_ms = now;
            self.max = n;
        }
        self.min = self.min.min(n);
        self.last = n;
        self.sum += n;
        self.ticks += 1;
        if full {
            self.first_at_capacity_ms.get_or_insert(now);
            self.episodes += u64::from(!self.last_full);
            self.at_capacity_ms += 1;
        }
        self.last_full = full;
    }
    pub fn join(&mut self, b: &Self) {
        if b.ticks == 0 {
            return;
        }
        if self.ticks == 0 {
            *self = b.clone();
            return;
        }
        self.min = self.min.min(b.min);
        if b.max > self.max {
            self.max = b.max;
            self.first_peak_ms = b.first_peak_ms;
        }
        self.last = b.last;
        self.sum += b.sum;
        self.ticks += b.ticks;
        self.at_capacity_ms += b.at_capacity_ms;
        self.first_at_capacity_ms = self.first_at_capacity_ms.or(b.first_at_capacity_ms);
        self.episodes += b.episodes - u64::from(self.last_full && b.first_full);
        self.last_full = b.last_full;
        self.transition_peak = self.transition_peak.max(b.transition_peak);
        self.first_touch_ms = self.first_touch_ms.or(b.first_touch_ms);
        if self.capacity != b.capacity {
            self.capacity = None;
        }
    }
}

pub type Histogram = BTreeMap<u64, u64>;
pub fn count(h: &mut Histogram, value: u64) {
    *h.entry(value).or_default() += 1;
}

#[derive(Default, Serialize, Deserialize)]
pub struct Route {
    pub started: u64,
    pub retries: u64,
    pub detached: u64,
    pub latency: Histogram,
    pub backoff: Histogram,
    pub detached_ms: Histogram,
    pub outcomes: BTreeMap<String, u64>,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Pool {
    pub open: Gauge,
    pub busy: Gauge,
    pub idle: Gauge,
    pub waiting: Gauge,
    pub opened: u64,
    pub reused: u64,
    pub retired: u64,
    pub warm_failures: u64,
    pub acquire: Histogram,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Replica {
    pub busy: Gauge,
    pub workers: Gauge,
    pub queued: Gauge,
    pub open: Gauge,
    pub available: Gauge,
    pub admitted: u64,
    pub refused: u64,
    pub pools: Vec<Pool>,
}
#[derive(Serialize, Deserialize)]
pub struct Bucket {
    pub start: u64,
    pub end: u64,
    pub routes: Vec<Route>,
    pub replicas: Vec<Replica>,
    pub live: Gauge,
    pub requests: u64,
    pub failed: u64,
    pub initial: u64,
    pub violations: u64,
}
impl Bucket {
    fn new(m: &Model, start: u64) -> Self {
        Self {
            start,
            end: start,
            live: Gauge::default(),
            requests: 0,
            failed: 0,
            initial: 0,
            violations: 0,
            routes: m.routes.iter().map(|_| Route::default()).collect(),
            replicas: m
                .actors
                .iter()
                .flat_map(|a| {
                    (0..a.replicas).map(|_| Replica {
                        pools: a.connections.iter().map(|_| Pool::default()).collect(),
                        ..Default::default()
                    })
                })
                .collect(),
        }
    }
}
#[derive(Serialize, Deserialize, Clone)]
pub struct Event {
    pub tick_ms: u64,
    pub kind: String,
    pub target: String,
    pub count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<u64>,
}

// Only a single-request inspection needs parent links. These observations
// live for the duration of a query and never enter a recording or checkpoint.
#[derive(Serialize)]
pub struct Operation {
    pub id: u64,
    pub parent: Option<u64>,
    pub attempt: usize,
}

pub struct Trace {
    pub root: u64,
    pub requests: Vec<Operation>,
    live: usize,
}

impl Trace {
    pub const MAX_EVENTS: usize = 10_000;

    pub fn new(root: u64) -> Self {
        Self {
            root,
            requests: vec![],
            live: 0,
        }
    }

    pub fn start(&mut self, id: u64, parent: Option<u64>, attempt: usize) {
        if self.requests.len() < Self::MAX_EVENTS {
            self.requests.push(Operation {
                id,
                parent,
                attempt,
            });
        }
        self.live += 1;
    }

    pub fn finish(&mut self) {
        self.live -= 1;
    }

    pub fn complete(&self) -> bool {
        !self.requests.is_empty() && self.live == 0
    }
}

pub struct Observer {
    pub bucket: Bucket,
    pub width: u64,
    pub events: Vec<Event>,
    pub detailed: bool,
    pub collect_events: bool,
    pub trace: Option<Trace>,
    pub decisions: BTreeMap<u64, u64>,
    grouped: BTreeMap<(usize, &'static str), usize>,
    last_tick: Option<u64>,
}
impl Observer {
    pub fn new(
        m: &Model,
        start: u64,
        width: u64,
        detailed: bool,
        collect_events: bool,
    ) -> Result<Self, String> {
        let cells: usize = m
            .actors
            .iter()
            .map(|a| a.replicas * (a.connections.len() + 1))
            .sum();
        if width == 0 || cells > 100_000 {
            return Err(
                "recording needs a positive bucket and at most 100000 replica and pool entries"
                    .into(),
            );
        }
        Ok(Self {
            bucket: Bucket::new(m, start),
            width,
            events: vec![],
            detailed,
            collect_events,
            trace: None,
            decisions: BTreeMap::new(),
            grouped: BTreeMap::new(),
            last_tick: None,
        })
    }
    pub fn rotate(&mut self, m: &Model) -> Bucket {
        let next = Bucket::new(m, self.bucket.end);
        self.grouped.clear();
        std::mem::replace(&mut self.bucket, next)
    }
    pub fn event(
        &mut self,
        m: &Model,
        t: u64,
        route: usize,
        kind: &'static str,
        id: u64,
        root: u64,
    ) {
        if !self.collect_events || self.events.len() > 200_000 {
            return;
        }
        if self
            .trace
            .as_ref()
            .is_some_and(|trace| trace.root != root || self.events.len() > Trace::MAX_EVENTS)
        {
            return;
        }
        if !self.detailed {
            if self.last_tick != Some(t) {
                self.grouped.clear();
                self.last_tick = Some(t);
            }
            if let Some(idx) = self.grouped.get(&(route, kind)) {
                self.events[*idx].count += 1;
                return;
            }
            self.grouped.insert((route, kind), self.events.len());
        }
        self.events.push(Event {
            tick_ms: t,
            kind: kind.into(),
            target: m.routes[route].name.clone(),
            count: 1,
            operation: Some(id),
            root: Some(root),
        });
    }
}
pub fn protocol(p: Protocol) -> &'static str {
    match p {
        Protocol::Http1 => "http1",
        Protocol::PostgresSimple => "postgres_simple",
    }
}
