//! Exact summary specialization. Every sampled cost belongs to one root until
//! its final reply is known. Only then may completions lose request identity.
//! See docs/formal/specification.md for the admissibility argument.
use super::*;
use report::RouteReport;

// Keep three records per operation below 3/4 of the reference scheduler's
// pending limit. Its stale-timer scan bound relies on this headroom.
const MAX_FANOUT_LIVE: u64 = MAX_PENDING as u64 / 4;

#[derive(Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Executor {
    #[default]
    Auto,
    Reference,
    Fanout,
}

struct Leaf<'a> {
    route: &'a Route,
    capacity: u64,
    salt: u64,
}

/// Construction is the only route into the specialized executor.
pub(crate) struct Plan<'a> {
    model: &'a Model,
    scenario: &'a Scenario,
    root: &'a Route,
    leaves: Vec<Leaf<'a>>,
    width: usize,
    rate: u64,
}

pub(crate) fn compile<'a>(
    m: &'a Model,
    s: &'a Scenario,
    rules: &Rules,
) -> Result<Plan<'a>, &'static str> {
    if m.routes.iter().any(|r| r.measurement.is_some()) {
        return Err("calibrated execution needs the reference scheduler");
    }
    let [stream] = s.workload.as_slice() else {
        return Err("requires one input stream");
    };
    if !stream.rps.is_fixed() || stream.deadline_ms.is_some() || !s.events.is_empty() {
        return Err("varying load, an external deadline or an event needs the reference executor");
    }
    if rules.has_objectives() || rules.pool != 1_000_000 {
        return Err("window objectives or a custom pressure threshold need individual outcomes");
    }
    let root = &m.routes[stream.entry];
    let calls = &s.calls[stream.entry];
    if calls.is_empty()
        || calls.len() + 1 != m.routes.len()
        || m.routes.len() != m.actors.len()
        || !s.gates[stream.entry].is_empty()
        || m.actors[root.actor].connections.len() != calls.len()
    {
        return Err("requires one root and one single-route service per independent call");
    }
    let rate = stream.rps.sample(0);
    let per_tick = rate.div_ceil(1000);
    let max_ms = m.routes.iter().map(|r| r.latency.max()).max().unwrap();
    // Bound a dense ring before converting durations to indices. Include the
    // extra failed attempt that can briefly coexist with every live root.
    if max_ms > 86_400_000
        || (max_ms + 1) * m.routes.len() as u64 > 1_000_000
        || per_tick * max_ms * m.routes.len() as u64 + 1 >= MAX_FANOUT_LIVE
    {
        return Err("completion calendar or transient live bound exceeds the specialization limit");
    }
    let mut seen = vec![false; m.actors.len()];
    for route in &m.routes {
        let actor = &m.actors[route.actor];
        if std::mem::replace(&mut seen[route.actor], true)
            || actor.replicas != 1
            || actor.queue.capacity != 0
            || !matches!(route.response_class(), Some(HttpClass::Ok))
            || route.latency.min() == 0
        {
            return Err(
                "requires single-replica HTTP success routes with positive work and no queues",
            );
        }
        // Strict headroom means a worker pressure finding is impossible.
        if actor.workers as u64 * rules.worker.0 <= per_tick * max_ms * 1_000_000 {
            return Err("cannot exclude worker pressure");
        }
    }
    let mut leaves = Vec::with_capacity(calls.len());
    let mut visited = vec![false; m.routes.len()];
    visited[stream.entry] = true;
    for (step, call) in calls.iter().enumerate() {
        let route = &m.routes[call.target];
        if std::mem::replace(&mut visited[call.target], true)
            || !s.calls[call.target].is_empty()
            || !m.actors[route.actor].connections.is_empty()
            || call.count != 1
            || call.probability_ppm != 1_000_000
        {
            return Err("only simultaneous unconditional calls to distinct leaves are eligible");
        }
        let edge = &m.actors[root.actor].connections[call.connection];
        let pool = edge.pool;
        if edge.network_ms.max() != 0
            || edge.retry.max_attempts != 1
            || edge.timeout_ms <= route.latency.max()
            || pool.queue.capacity != 0
            || pool.min_size != 0
            || pool.idle_timeout_ms.is_some()
            || pool.max_lifetime_ms.is_some()
        {
            return Err(
                "network time, retries, attainable deadlines or managed pools require individual execution",
            );
        }
        if step != 0 && (pool.size as u64) < per_tick * route.latency.max() {
            return Err("a later pool could reject after earlier calls have started");
        }
        leaves.push(Leaf {
            route,
            capacity: pool.size as u64,
            salt: branch_salt(step, 0, 1),
        });
    }
    Ok(Plan {
        model: m,
        scenario: s,
        root,
        leaves,
        width: max_ms as usize + 1,
        rate,
    })
}

struct Calendar {
    due: Vec<u64>,
    histogram: Vec<u64>,
    live: u64,
}
impl Calendar {
    fn new(width: usize) -> Self {
        Self {
            due: vec![0; width],
            histogram: vec![0; width],
            live: 0,
        }
    }
    fn schedule(&mut self, slot: usize, duration: usize) {
        let size = self.due.len();
        self.due[(slot + duration) % size] += 1;
        self.histogram[duration] += 1;
    }
    fn report(self, successes: u64, failures: u64, reason: End) -> Result<RouteReport, String> {
        let mut samples = Samples::default();
        for (ms, n) in self.histogram.into_iter().enumerate() {
            if n > 0 {
                samples.latency.insert(ms as u64, n);
                samples.count += n;
            }
        }
        if self.live != 0 || samples.count != successes {
            return Err("fanout accounting failed after drain".into());
        }
        let mut reasons = BTreeMap::new();
        if failures > 0 {
            reasons.insert(reason.label().to_owned(), failures);
        }
        Ok(RouteReport {
            attempts: successes + failures,
            completed: successes + failures,
            failures,
            p99_ms: samples.percentile(99),
            detached: 0,
            detached_ms: 0,
            reasons,
        })
    }
}

impl Plan<'_> {
    pub(crate) fn run(
        self,
        mut tick: impl FnMut(u64) -> Result<(), String>,
    ) -> Result<Report, String> {
        let s = self.scenario;
        let stream = &s.workload[0];
        let mut findings = invariant::static_checks(self.model, s)?;
        let mut calendars: Vec<_> = (0..=self.leaves.len())
            .map(|_| Calendar::new(self.width))
            .collect();
        let mut requests = 0;
        let mut failed = 0;
        let mut peak = 0;
        let mut work = 0u128;
        let mut lifetime = 0u128;
        let mut operations = 0;
        let mut carry = 0;
        let mut now = 0;
        let cost = 2 * calendars.len() as u64;
        loop {
            if now * cost > MAX_SCANS {
                return Err("frame scan budget exceeded. Reduce duration or replica count".into());
            }
            tick(now)?;
            let slot = now as usize % self.width;
            for c in &mut calendars {
                c.live -= std::mem::take(&mut c.due[slot]);
            }
            if (stream.start_ms..stream.end_ms).contains(&now) {
                carry += self.rate;
                let arrivals = carry / 1000;
                carry %= 1000;
                // All roots are created first. A rejection on the first
                // launch terminates that root before its next launch.
                let admitted = arrivals.min(self.leaves[0].capacity - calendars[1].live);
                let skipped = arrivals - admitted;
                operations += admitted * calendars.len() as u64 + skipped * 2;
                if operations >= MAX_STARTS {
                    return Err(budget("starts", MAX_STARTS, MAX_STARTS - 1, now));
                }
                for ordinal in requests..requests + admitted {
                    let key = root_key(s.seed, 0, ordinal);
                    let mut last = self.root.latency.sample(World::mix(key ^ 1));
                    for (leaf, c) in self.leaves.iter().zip(&mut calendars[1..]) {
                        let child = World::mix(key ^ leaf.salt);
                        let ms = leaf.route.latency.sample(World::mix(child ^ 1));
                        c.schedule(slot, ms as usize);
                        last = last.max(ms);
                        lifetime += ms as u128;
                    }
                    calendars[0].schedule(slot, last as usize);
                    lifetime += last as u128;
                }
                requests += arrivals;
                failed += skipped;
                calendars[0].live += admitted;
                for (leaf, c) in self.leaves.iter().zip(&mut calendars[1..]) {
                    c.live += admitted;
                    if admitted > 0 && c.live == leaf.capacity {
                        let from = &self.model.actors[self.root.actor].name;
                        let to = &self.model.actors[leaf.route.actor].name;
                        findings.fail(
                            format!("connection_pool_utilization {from}-0 -> {to}"),
                            Some(now),
                            || format!("{} of {} leases in use", c.live, leaf.capacity),
                        );
                    }
                }
                let live: u64 = calendars.iter().map(|c| c.live).sum();
                peak = peak.max(live + skipped + u64::from(skipped > 0));
            }
            let active: u64 = calendars.iter().map(|c| c.live).sum();
            work += active as u128;
            if now + 1 >= s.duration_ms && active == 0 {
                break;
            }
            now += 1;
        }
        if lifetime != work {
            return Err("fanout work conservation failed".into());
        }
        let mut routes = BTreeMap::new();
        let mut results = calendars.into_iter();
        routes.insert(
            self.root.name.clone(),
            results
                .next()
                .unwrap()
                .report(requests - failed, failed, End::Downstream)?,
        );
        for (i, (leaf, c)) in self.leaves.iter().zip(results).enumerate() {
            routes.insert(
                leaf.route.name.clone(),
                c.report(
                    requests - failed,
                    if i == 0 { failed } else { 0 },
                    End::PoolFull,
                )?,
            );
        }
        if requests == 0 {
            findings
                .insufficient
                .push("Workload generated no requests".into());
        }
        Ok(Report {
            calibration: None,
            scenario: s.name.clone(),
            seed: s.seed,
            tick_ms: now,
            requests,
            failed_requests: failed,
            operations,
            peak_live_operations: peak,
            operation_ms: lifetime,
            occupancy_ms: work,
            routes,
            peak_connections: BTreeMap::new(),
            findings,
            snapshot: None,
        })
    }
}
