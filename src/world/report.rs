use super::*;

#[derive(Serialize, Deserialize)]
pub struct RouteReport {
    pub detached: u64,
    pub detached_ms: u64,
    pub attempts: u64,
    pub completed: u64,
    pub failures: u64,
    pub p99_ms: Option<u64>,
    pub reasons: BTreeMap<String, u64>,
}
#[derive(Serialize, Deserialize)]
pub struct Report {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibration: Option<crate::calibration::Evidence>,
    pub scenario: String,
    pub seed: u64,
    pub tick_ms: u64,
    pub requests: u64,
    pub failed_requests: u64,
    pub operations: u64,
    pub peak_live_operations: u64,
    pub operation_ms: u128,
    pub occupancy_ms: u128,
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
    dns_until_ms: u64,
    round_robin_cursor: usize,
    idle_by_replica: BTreeMap<String, usize>,
    waiting_in_arrival_order: Vec<u64>,
}
#[derive(Serialize, Deserialize)]
pub struct LiveRequest {
    id: u64,
    root: u64,
    parent: Option<u64>,
    pub route: String,
    pub caller_done_ms: Option<Tick>,
    cancel_at_ms: Option<Tick>,
    replica: Option<String>,
    elapsed_ms: u64,
    deadline_ms: Option<u64>,
    receiver_deadline_ms: Option<u64>,
    attempt: usize,
    state: State,
    pending_answers: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blocked_calls: BTreeMap<String, usize>,
    local_done: bool,
}

fn sustained(used: usize, cap: usize, policy: (u64, u64), ticks: &mut u64) -> bool {
    if cap == 0 || used as u64 * 1_000_000 < cap as u64 * policy.0 {
        *ticks = 0;
        return false;
    }
    *ticks += 1;
    *ticks == policy.1
}
impl World<'_> {
    pub(super) fn sample_resources(&mut self) {
        if let Some(o) = &mut self.obs {
            let t = self.k.now;
            for (p, r) in self.k.pods.iter().zip(&mut o.bucket.replicas) {
                let a = &self.m.actors[p.actor];
                let cap = match self.k.effects[p.actor] {
                    Some(Effect::Workers(n)) => n,
                    _ => a.workers,
                };
                let available = !matches!(self.k.effects[p.actor],Some(Effect::UnavailableReplicas(n)) if p.number<n);
                r.available.sample(t, available as usize, None);
                r.workers.sample(t, cap, None);
                r.busy.sample(t, p.busy, Some(cap));
                r.queued.sample(t, p.waiting.len(), Some(a.queue.capacity));
                if a.is_database() {
                    r.open.sample(t, p.open, a.max_connections());
                }
                for ((pool, q), c) in p.pools.iter().zip(&mut r.pools).zip(&a.connections) {
                    let cap = Some(c.pool.size);
                    q.open.sample(t, pool.busy + pool.idle.len(), cap);
                    q.busy.sample(t, pool.busy, cap);
                    q.idle.sample(t, pool.idle.len(), cap);
                    q.waiting
                        .sample(t, pool.waiting.len(), Some(c.pool.queue.capacity));
                }
            }
        }
        // Positive worker limits and owner cancellation imply that a
        // waiting ticket always has an active worker on this replica.
        // Visit the first idle tick too, to reset sustained counters.
        let mut kept = 0;
        for index in 0..self.k.sampled.len() {
            let i = self.k.sampled[index];
            let cap = self.capacity(i);
            let pod = &mut self.k.pods[i];
            let spec = &self.m.actors[pod.actor];
            if pod.busy > 0 {
                self.k.sampled[kept] = i;
                kept += 1;
            } else {
                debug_assert!(
                    pod.waiting.is_empty() && pod.pools.iter().all(|q| q.waiting.is_empty())
                );
                pod.sampled = false;
            }
            let name = &spec.name;
            let number = pod.number;
            if sustained(pod.busy, cap, self.rules.worker, &mut pod.worker_ticks) {
                self.k.findings.fail(
                    format!("worker_utilization {name}-{number}"),
                    Some(self.k.now),
                    || {
                        format!(
                            "{} of {cap} workers busy for {}ms",
                            pod.busy, pod.worker_ticks
                        )
                    },
                );
            }
            if sustained(
                pod.waiting.len(),
                spec.queue.capacity,
                self.rules.queue,
                &mut pod.queue_ticks,
            ) {
                self.k.findings.fail(
                    format!("queue_utilization {name}-{number}"),
                    Some(self.k.now),
                    || {
                        format!(
                            "{} waiting for workers, {}ms above threshold",
                            pod.waiting.len(),
                            pod.queue_ticks
                        )
                    },
                );
            }
            for (p, conn) in pod.pools.iter_mut().zip(&spec.connections) {
                if sustained(
                    p.waiting.len(),
                    conn.pool.queue.capacity,
                    self.rules.queue,
                    &mut p.queue_ticks,
                ) {
                    self.k.findings.fail(
                        format!(
                            "queue_utilization {name}-{number} -> {}",
                            self.m.actors[conn.target].name
                        ),
                        Some(self.k.now),
                        || {
                            format!(
                                "{} waiting for a lease, {}ms above threshold",
                                p.waiting.len(),
                                p.queue_ticks
                            )
                        },
                    );
                }
            }
        }
        self.k.sampled.truncate(kept);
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
                            self.m.actors[c.target].name.clone(),
                            PoolView {
                                busy: q.busy,
                                idle: q.idle.len(),
                                retired: q.retired,
                                warm_failures: q.warm_failures,
                                waiting: q.waiting.len(),
                                peak: q.peak,
                                dns_until_ms: q.router.resolver.until,
                                round_robin_cursor: q.router.cursor,
                                idle_by_replica,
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
                route: self.m.routes[r.route].name.clone(),
                caller_done_ms: r.detached.map(|d| d.since),
                cancel_at_ms: r.detached.and_then(|d| d.cancel_at),
                replica: r.pod.map(|p| self.instance(p)),
                elapsed_ms: self.k.now - r.start,
                deadline_ms: r.deadline,
                receiver_deadline_ms: r.receiver_deadline,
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
                local_done: r.local_done,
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
        if self.replay.is_none() && self.k.requests == 0 {
            self.k
                .findings
                .insufficient
                .push("Workload generated no requests".into());
        }
        let final_frame = self.k.now + 1 >= self.s.duration_ms && self.k.jobs.active == 0;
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
            .enumerate()
            .map(|(i, s)| {
                (
                    self.m.routes[i].name.clone(),
                    RouteReport {
                        detached: s.detached,
                        detached_ms: s.detached_ms,
                        attempts: s.submitted,
                        completed: s.samples.count,
                        failures: s.samples.failed,
                        p99_ms: s.samples.percentile(99),
                        reasons: s.reasons,
                    },
                )
            })
            .collect();
        if self.replay.is_none()
            && let Some(e) = self.s.timing.as_ref().and_then(|f| f.evidence.as_ref())
        {
            if let Some(reason) = e.missing()
                && !self.k.findings.insufficient.iter().any(|r| r == reason)
            {
                self.k.findings.insufficient.push(reason.into());
            }
            if e.untested_models > 0 {
                self.k.findings.insufficient.push(format!(
                    "{} mixed schedules exceeded the 64-trial budget",
                    e.untested_models
                ));
            } else if e.classification == "insufficient_evidence"
                && self.k.findings.insufficient.is_empty()
            {
                self.k
                    .findings
                    .insufficient
                    .push("At least one paired run lacked evidence".into());
            }
        }
        Report {
            calibration: if self.replay.is_none() {
                self.s.timing.as_ref().and_then(|f| f.evidence.clone())
            } else {
                None
            },
            scenario: self.s.name.clone(),
            seed: self.s.seed,
            tick_ms: self.k.now,
            requests: self.k.requests,
            failed_requests: self.k.failed_requests,
            operations: self.k.jobs.serial,
            peak_live_operations: self.k.jobs.peak,
            operation_ms: self.k.lifetime,
            occupancy_ms: self.k.work_area,
            routes,
            peak_connections,
            findings: self.k.findings,
            snapshot,
        }
    }
}
