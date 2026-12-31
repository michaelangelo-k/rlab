use super::*;

// A direct request and a dependency can address the same receiver with
// different timers. Track the issuing sites, using compiled indices only
// in the kernel. Missing observations in a report use stable identities.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "origin")]
pub(crate) enum UnobservedTimer {
    Stream {
        stream_id: String,
        timeout_ps: u64,
    },
    Call {
        route_id: String,
        call_id: String,
        timeout_ps: u64,
    },
}

#[derive(Serialize, Deserialize)]
pub(super) struct TimerCoverage {
    pub(super) streams: Vec<bool>,
    pub(super) calls: Vec<Vec<bool>>,
}
impl TimerCoverage {
    pub(super) fn new(s: &Scenario, started: bool) -> Self {
        Self {
            streams: vec![started; s.workload.len()],
            calls: s
                .calls
                .iter()
                .map(|calls| vec![started; calls.len()])
                .collect(),
        }
    }

    pub(super) fn missing(&self, m: &Model, s: &Scenario) -> Vec<Vec<UnobservedTimer>> {
        let mut missing = (0..m.routes.len()).map(|_| Vec::new()).collect::<Vec<_>>();
        for (stream, &started) in s.workload.iter().zip(&self.streams) {
            if !started && let Some(timeout_ps) = stream.timeout_ps {
                missing[stream.entry].push(UnobservedTimer::Stream {
                    stream_id: stream.id.clone(),
                    timeout_ps,
                });
            }
        }
        for (i, calls) in s.calls.iter().enumerate() {
            let from = &m.routes[i];
            for (j, call) in calls.iter().enumerate() {
                if !self.calls[i][j] {
                    let policy = &m.actors[from.actor].connections[call.connection];
                    missing[call.target].push(UnobservedTimer::Call {
                        route_id: from.id.clone(),
                        call_id: s.call_ids[i][j].clone(),
                        timeout_ps: policy.timeout_ps,
                    });
                }
            }
        }
        missing
    }
}

#[derive(Serialize, Deserialize)]
pub struct RouteReport {
    pub detached: u64,
    pub detached_ps: u128,
    pub attempts: u64,
    pub timed_attempts: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unobserved_timers: Vec<UnobservedTimer>,
    pub completed: u64,
    pub failures: u64,
    pub p99_ps: Option<u64>,
    pub reasons: BTreeMap<String, u64>,
}
#[derive(Serialize, Deserialize)]
pub struct Report {
    #[serde(skip)]
    pub root_failures: Vec<u64>,
    #[serde(skip)]
    pub scans: u64,
    /// General execution costs when the study used a specialized summary.
    #[serde(skip)]
    pub replay_scans: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<crate::calibration::Evidence>,
    pub scenario: String,
    #[serde(rename = "repetition")]
    pub seed: u64,
    pub tick_ps: u64,
    pub requests: u64,
    pub failed_requests: u64,
    pub operations: u64,
    pub peak_live_operations: u64,
    pub operation_ps: u128,
    pub occupancy_ps: u128,
    pub routes: BTreeMap<String, RouteReport>,
    pub peak_connections: BTreeMap<String, usize>,
    #[serde(flatten)]
    pub findings: Findings,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Snapshot>,
}
#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub actors: BTreeMap<String, Instance>,
    pub changes: VecDeque<String>,
    pub requests: Vec<LiveRequest>,
}
#[derive(Serialize, Deserialize)]
pub struct Instance {
    pub busy: usize,
    pub queued: usize,
    pub open: usize,
    pub postgres_sessions: usize,
    pub workers: usize,
    pub pools: BTreeMap<String, PoolView>,
}

#[derive(Serialize, Deserialize)]
pub struct PoolView {
    busy: usize,
    idle: usize,
    retired: u64,
    warm_failures: u64,
    waiting: usize,
    peak: usize,
    dns_until_ps: u64,
    round_robin_cursor: u64,
    outstanding_by_replica: BTreeMap<String, usize>,
    idle_by_replica: BTreeMap<String, usize>,
    waiting_in_arrival_order: Vec<u64>,
}
#[derive(Serialize, Deserialize)]
pub struct LiveRequest {
    id: u64,
    root: u64,
    logical_root: String,
    logical_operation: String,
    parent: Option<u64>,
    pub route: String,
    pub caller_done_ps: Option<Time>,
    cancel_at_ps: Option<Time>,
    replica: Option<String>,
    elapsed_ps: u64,
    expires_at_ps: Option<u64>,
    receiver_expires_at_ps: Option<u64>,
    attempt: usize,
    state: State,
    pending_answers: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blocked_calls: BTreeMap<String, usize>,
    processing_complete: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum Pressure {
    Worker(usize),
    Queue(usize),
    Pool(usize, usize),
}

fn watch(
    alarms: &mut BTreeSet<(Time, Pressure)>,
    owner: Pressure,
    at: &mut Option<Time>,
    now: Time,
    used: usize,
    cap: usize,
    policy: (u64, u64),
) -> Result<(), String> {
    let full = cap > 0 && used as u64 * 1_000_000 >= cap as u64 * policy.0;
    match (*at, full) {
        (None, true) => {
            let when = now
                .checked_add(policy.1)
                .ok_or("saturation timer overflow")?;
            alarms.insert((when, owner));
            *at = Some(when);
        }
        (Some(t), false) => {
            alarms.remove(&(t, owner));
            *at = None;
        }
        _ => {}
    }
    Ok(())
}

impl World<'_> {
    pub(super) fn fire_alarms(&mut self) {
        while let Some(&(t, owner)) = self.k.alarms.first() {
            if t > self.k.now {
                break;
            }
            self.k.alarms.pop_first();
            self.k.scans += 1;
            let (Pressure::Worker(i) | Pressure::Queue(i) | Pressure::Pool(i, _)) = owner;
            let r = &self.k.pods[i];
            let spec = &self.m.actors[r.actor];
            let number = r.number;
            let name = &spec.name;
            let capacity = self.capacity(i);
            match owner {
                Pressure::Worker(_) => self.k.findings.fail(
                    || invariant::Builtin::Worker(spec.id.clone(), number),
                    format!("worker_utilization {name}-{number}"),
                    Some(t),
                    || {
                        format!(
                            "{} of {} workers busy for {}ms",
                            r.busy,
                            capacity,
                            milliseconds(self.rules.worker.1)
                        )
                    },
                ),
                Pressure::Queue(_) => self.k.findings.fail(
                    || invariant::Builtin::Queue(spec.id.clone(), number),
                    format!("queue_utilization {name}-{number}"),
                    Some(t),
                    || {
                        format!(
                            "{} waiting for workers, {}ms above threshold",
                            r.waiting.len(),
                            milliseconds(self.rules.queue.1)
                        )
                    },
                ),
                Pressure::Pool(_, k) => {
                    let conn = &spec.connections[k];
                    self.k.findings.fail(
                        || {
                            invariant::Builtin::PoolQueue(
                                spec.id.clone(),
                                number,
                                conn.target_identity(self.m),
                            )
                        },
                        format!(
                            "queue_utilization {name}-{number} -> {}",
                            conn.target_label(self.m)
                        ),
                        Some(t),
                        || {
                            format!(
                                "{} waiting for a lease, {}ms above threshold",
                                r.pools[k].waiting.len(),
                                milliseconds(self.rules.queue.1)
                            )
                        },
                    )
                }
            }
        }
    }

    pub(super) fn update_resources(&mut self) -> Result<(), String> {
        let now = self.k.now;
        self.k.scans += (self.k.changed.len() + self.k.changed_pools.len()) as u64;
        for &i in &self.k.changed {
            let cap = self.capacity(i);
            let pod = &mut self.k.pods[i];
            let queue = self.m.actors[pod.actor].queue;
            watch(
                &mut self.k.alarms,
                Pressure::Worker(i),
                &mut pod.worker_alarm,
                now,
                pod.busy,
                cap,
                self.rules.worker,
            )?;
            watch(
                &mut self.k.alarms,
                Pressure::Queue(i),
                &mut pod.queue_alarm,
                now,
                pod.waiting.len(),
                queue.capacity,
                self.rules.queue,
            )?;
            pod.changed = false;
        }
        for &(i, k) in &self.k.changed_pools {
            let pod = &mut self.k.pods[i];
            let state = &mut pod.pools[k];
            let spec = self.m.actors[pod.actor].connections[k].pool;
            watch(
                &mut self.k.alarms,
                Pressure::Pool(i, k),
                &mut state.queue_alarm,
                now,
                state.waiting.len(),
                spec.queue.capacity,
                self.rules.queue,
            )?;
            state.reschedule(&mut self.k.maintenance, now, i, k, spec)?;
            state.changed = false;
        }
        if let Some(obs) = self.obs.as_deref_mut().filter(|o| o.trace.is_none()) {
            let b = &mut obs.bucket;
            let start = b.start;
            b.live.update(start, now, self.k.jobs.active as usize, None);
            let mut pod_gauges = |i: usize| {
                let p = &self.k.pods[i];
                let r = &mut b.replicas[i];
                let a = &self.m.actors[p.actor];
                let cap = match self.k.effects[p.actor] {
                    Some(Effect::Workers(n)) => n,
                    _ => a.workers,
                };
                let available = !matches!(self.k.effects[p.actor],Some(Effect::UnavailableReplicas(n)) if p.number<n);
                r.available.update(start, now, available as usize, None);
                r.workers.update(start, now, cap, None);
                r.busy.update(start, now, p.busy, Some(cap));
                r.queued
                    .update(start, now, p.waiting.len(), Some(a.queue.capacity));
                if let Some(n) = a.max_connections() {
                    r.open.update(start, now, p.pg_sessions, Some(n));
                }
            };
            if start == now {
                for i in 0..self.k.pods.len() {
                    pod_gauges(i)
                }
            } else {
                for &i in &self.k.changed {
                    pod_gauges(i)
                }
            }
            let mut pool_gauges = |i: usize, k: usize| {
                let pod = &self.k.pods[i];
                let p = &pod.pools[k];
                let spec = self.m.actors[pod.actor].connections[k].pool;
                let q = &mut b.replicas[i].pools[k];
                let cap = Some(spec.size);
                q.open.update(start, now, p.busy + p.idle.len(), cap);
                q.busy.update(start, now, p.busy, cap);
                q.idle.update(start, now, p.idle.len(), cap);
                q.waiting
                    .update(start, now, p.waiting.len(), Some(spec.queue.capacity));
            };
            if start == now {
                for (i, p) in self.k.pods.iter().enumerate() {
                    for k in 0..p.pools.len() {
                        pool_gauges(i, k)
                    }
                }
            } else {
                for &(i, k) in &self.k.changed_pools {
                    pool_gauges(i, k)
                }
            }
        }
        self.k.changed.clear();
        self.k.changed_pools.clear();
        Ok(())
    }
    fn instance(&self, p: usize) -> String {
        let pod = &self.k.pods[p];
        format!("{}-{}", self.m.actors[pod.actor].name, pod.number)
    }
    fn snapshot(&self) -> Snapshot {
        let actors = self
            .k
            .pods
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let spec = &self.m.actors[p.actor];
                let pools = p
                    .pools
                    .iter()
                    .zip(&spec.connections)
                    .map(|(q, c)| {
                        let mut idle_by_replica = BTreeMap::new();
                        for dest in q.idle.destinations() {
                            *idle_by_replica.entry(self.instance(dest)).or_default() += 1;
                        }
                        (
                            c.target_label(self.m),
                            PoolView {
                                busy: q.busy,
                                idle: q.idle.len(),
                                retired: q.retired,
                                warm_failures: q.warm_failures,
                                waiting: q.waiting.len(),
                                peak: q.peak,
                                dns_until_ps: q.router.resolver.until,
                                round_robin_cursor: q.router.cursor,
                                idle_by_replica,
                                outstanding_by_replica: q
                                    .outstanding
                                    .iter()
                                    .map(|(&p, &n)| (self.instance(p), n))
                                    .collect(),
                                waiting_in_arrival_order: q
                                    .waiting
                                    .values()
                                    .map(|id| id.serial)
                                    .collect(),
                            },
                        )
                    })
                    .collect();
                (
                    self.instance(i),
                    Instance {
                        busy: p.busy,
                        queued: p.waiting.len(),
                        open: p.open,
                        postgres_sessions: p.pg_sessions,
                        workers: self.capacity(i),
                        pools,
                    },
                )
            })
            .collect();
        let requests = self
            .k
            .jobs
            .slots
            .iter()
            .flatten()
            .map(|r| LiveRequest {
                id: r.id.serial,
                root: r.root,
                logical_root: format!("{:016x}", r.logical_root),
                logical_operation: r.identity().logical_operation(),
                route: self.m.routes[r.route].name.clone(),
                caller_done_ps: r.detached.map(|d| d.since),
                cancel_at_ps: r.detached.and_then(|d| d.cancel_at),
                replica: r.pod.map(|p| self.instance(p)),
                elapsed_ps: self.k.now - r.start,
                expires_at_ps: r.deadline,
                receiver_expires_at_ps: r.receiver_deadline,
                attempt: r.parent.map_or(1, |b| b.attempt),
                state: r.state,
                pending_answers: r.remaining,
                blocked_calls: {
                    let mut counts = BTreeMap::new();
                    for (step, gate) in r.steps.iter().enumerate() {
                        if gate.blocked_by > 0 && gate.outstanding > 0 {
                            let target = self.s.calls[r.route][step].target;
                            *counts
                                .entry(self.m.routes[target].name.clone())
                                .or_default() += gate.outstanding;
                        }
                    }
                    counts
                },
                processing_complete: r.processing_complete,
                parent: r.parent.map(|b| b.parent.serial),
            })
            .collect();
        Snapshot {
            actors,
            changes: self.changes.clone(),
            requests,
        }
    }
    pub(super) fn report(mut self) -> Report {
        let scans = self.scan_units();
        // Request inspection reads its own event stream. Materializing all
        // live jobs here would scale with system load instead of trace size.
        let snapshot = self
            .replay
            .filter(|_| self.obs.as_ref().is_none_or(|o| o.trace.is_none()))
            .map(|_| self.snapshot());
        let peak_connections = self
            .k
            .pods
            .iter()
            .enumerate()
            .filter(|(_, r)| self.m.actors[r.actor].is_database())
            .map(|(i, p)| (self.instance(i), p.peak_open))
            .collect();
        let final_frame = self.k.now + 1 >= self.s.duration_ps && self.k.jobs.active == 0;
        if final_frame && self.k.requests == 0 {
            self.k.findings.gap(
                crate::invariant::Gap::NoRequests,
                "Workload generated no requests".into(),
            );
        }
        if !final_frame {
            for r in self.k.jobs.slots.iter().flatten() {
                if r.detached.is_none() {
                    self.k.windows.pending(r.route, r.start);
                }
            }
        }
        self.k.windows.finish(
            self.m,
            self.k.now + 1,
            final_frame,
            &mut self.k.findings,
            |at| {
                if let Some(obs) = &mut self.obs {
                    *obs.decisions.entry(at).or_default() += 1;
                }
            },
        );
        let routes = self
            .k
            .stats
            .into_iter()
            .zip(self.k.timer_coverage.missing(self.m, self.s))
            .enumerate()
            .map(|(i, (s, unobserved_timers))| {
                (
                    self.m.routes[i].name.clone(),
                    RouteReport {
                        detached: s.detached,
                        detached_ps: s.detached_ps,
                        attempts: s.submitted,
                        timed_attempts: s.timed_attempts,
                        unobserved_timers,
                        completed: s.samples.count,
                        failures: s.samples.failed,
                        p99_ps: s.samples.percentile(99),
                        reasons: s.reasons,
                    },
                )
            })
            .collect();
        self.k.root_failures.sort_unstable();
        Report {
            calibration: None,
            scans,
            replay_scans: scans,
            root_failures: self.k.root_failures,
            scenario: self.s.name.clone(),
            seed: self.s.seed,
            tick_ps: self.k.now,
            requests: self.k.requests,
            failed_requests: self.k.failed_requests,
            operations: self.k.jobs.serial,
            peak_live_operations: self.k.jobs.peak,
            operation_ps: self.k.lifetime,
            occupancy_ps: self.k.work_area,
            routes,
            peak_connections,
            findings: self.k.findings,
            snapshot,
        }
    }
}
