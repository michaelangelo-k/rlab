use super::*;

// Ticket order follows actual arrival, which may differ from launch order.
// Cancellation removes exactly one ticket in logarithmic time.
fn pop(q: &mut BTreeMap<u64, Id>, d: Discipline) -> Option<Id> {
    match d {
        Discipline::Fifo => q.pop_first().map(|(_, id)| id),
        Discipline::Lifo => q.pop_last().map(|(_, id)| id),
    }
}

// Separate the pool seed and its counter. A symmetric XOR of two
// mixed values would correlate the nth choice of pool i with the ith
// choice of pool n, for every seed.
fn endpoint_draw(seed: u64, pool: u64, selection: u64) -> u64 {
    World::mix(World::mix(seed ^ pool).wrapping_add(selection.wrapping_mul(0x9e3779b97f4a7c15)))
}

impl World<'_> {
    pub(super) fn unavailable(&self, actor: usize) -> usize {
        match self.k.effects[actor] {
            Some(Effect::UnavailableReplicas(n)) => n,
            _ => 0,
        }
    }
    pub(super) fn capacity(&self, p: usize) -> usize {
        let actor = self.k.pods[p].actor;
        match self.k.effects[actor] {
            Some(Effect::Workers(n)) => n,
            _ => self.m.actors[actor].workers,
        }
    }
    pub(super) fn launch(&mut self, branch: Branch) {
        let Some(parent) = self.k.jobs.get(branch.parent) else {
            return;
        };
        let source = parent.pod.unwrap();
        let k = branch.call.connection;
        let conn = &self.m.actors[self.k.pods[source].actor].connections[k];
        let mut until = self.k.now + conn.timeout_ms;
        if conn.propagate_deadline {
            until = until.min(parent.receiver_deadline.unwrap_or(u64::MAX))
        }
        let id = self.start(branch.call.target, Some(until), Some(branch));
        self.k.jobs.live(branch.parent).children[branch.slot] = Some(id);
        self.drain_pool(source, k);
        // An older waiter can fail synchronously during handoff. If it
        // shared this parent, fail-fast cancellation already closed us.
        if self.k.jobs.get(id).is_none() {
            return;
        }
        let pool = &mut self.k.pods[source].pools[k];
        if pool.busy < conn.pool.size {
            self.acquire(id, source, k)
        } else if pool.waiting.len() < conn.pool.queue.capacity {
            self.k.enqueued += 1;
            pool.waiting.insert(self.k.enqueued, id);
            self.k.jobs.live(id).ticket = self.k.enqueued;
            self.k.jobs.live(id).state = State::Pool;
            self.timer(
                self.k.now + conn.pool.acquire_timeout_ms,
                Timer::AcquireTimeout(id),
            );
        } else {
            self.end(id, End::PoolFull)
        }
    }

    /// A session pins its destination. Consult DNS and the balancer only
    /// on a new connection, never on a pooled query.
    pub(super) fn open(&mut self, source: usize, k: usize) -> Result<usize, End> {
        let conn = &self.m.actors[self.k.pods[source].actor].connections[k];
        let a = conn.target;
        let spec = &self.m.actors[a];
        let base = self.k.bases[a];
        let first = self.unavailable(a);
        // Global pod offsets shift when an unrelated service scales.
        // Keep the random stream local to this logical pool.
        let owner = &self.k.pods[source];
        let pool_key = ((owner.actor as u64) << 40) | ((owner.number as u64) << 20) | k as u64;
        let router = &mut self.k.pods[source].pools[k].router;
        if self.k.now >= router.resolver.until {
            router.resolver = Resolver {
                until: self.k.now + conn.dns_ttl_ms.unwrap_or(0),
                first,
            };
        }
        let offset = router.resolver.first;
        let n = spec.replicas - offset;
        self.k.open_units += match conn.balance {
            Balance::LeastLoaded => n.max(1) as u64,
            _ => 1,
        };
        if n == 0 {
            return Err(End::Unavailable);
        }
        let start = base + offset;
        let p = match conn.balance {
            Balance::RoundRobin => {
                let p = start + router.cursor % n;
                router.cursor += 1;
                p
            }
            Balance::Random => {
                router.cursor += 1;
                let draw = endpoint_draw(self.s.seed, pool_key, router.cursor as u64);
                start + ((draw as u128 * n as u128) >> 64) as usize
            }
            Balance::LeastLoaded => (start..start + n)
                .min_by_key(|&i| {
                    let r = &self.k.pods[i];
                    (r.busy + r.waiting.len(), r.open)
                })
                .unwrap(),
        };
        if p < base + first {
            return Err(End::Unavailable);
        }
        let pod = &mut self.k.pods[p];
        match conn.protocol {
            Protocol::Http1 => {}
            Protocol::PostgresSimple => {
                let cap = spec.max_connections().expect("validated postgres endpoint");
                if pod.open >= cap {
                    if let Some(o) = &mut self.obs {
                        o.bucket.replicas[p].refused += 1;
                    }
                    return Err(End::ConnectionLimit);
                }
                if !pod.high
                    && (pod.open + 1) as u64 * 1_000_000 >= self.rules.database * cap as u64
                {
                    pod.high = true;
                    self.k.findings.fail(
                        format!(
                            "database_connection_utilization {}-{}",
                            spec.name, pod.number
                        ),
                        Some(self.k.now),
                        || format!("{} of {cap} connections open", pod.open + 1),
                    );
                }
            }
        }
        self.k.sessions += 1;
        pod.open += 1;
        if let Some(o) = &mut self.obs {
            if let Some(c) = spec.max_connections() {
                o.bucket.replicas[p].open.touch(self.k.now, pod.open, c);
            }
            let r = &mut o.bucket.replicas[source].pools[k];
            r.opened += 1;
        }
        pod.peak_open = pod.peak_open.max(pod.open);
        Ok(p)
    }
    fn acquire(&mut self, id: Id, source: usize, k: usize) {
        let src = &self.m.actors[self.k.pods[source].actor];
        let conn = &src.connections[k];
        let size = conn.pool.size;
        let number = self.k.pods[source].number;
        let pool = &mut self.k.pods[source].pools[k];
        pool.busy += 1;
        if let Some(o) = &mut self.obs {
            let q = &mut o.bucket.replicas[source].pools[k];
            q.busy.touch(self.k.now, pool.busy, size);
            q.reused += u64::from(pool.idle.len() > 0);
            count(
                &mut q.acquire,
                self.k.now - self.k.jobs.get(id).unwrap().start,
            );
        }
        pool.peak = pool.peak.max(pool.busy);
        if !pool.full && pool.busy as u64 * 1_000_000 >= size as u64 * self.rules.pool {
            pool.full = true;
            self.k.findings.fail(
                format!(
                    "connection_pool_utilization {}-{number} -> {}",
                    src.name, self.m.actors[conn.target].name
                ),
                Some(self.k.now),
                || format!("{} of {size} leases in use", pool.busy),
            );
        }
        let idle = pool.idle.take(conn.pool);
        let r = self.k.jobs.live(id);
        r.lease = Some((source, k));
        r.state = State::Transit;
        let (p, opened_at) = match idle {
            Some(session) => session,
            None => match self.open(source, k) {
                Ok(p) => (p, self.k.now),
                Err(e) => {
                    self.end(id, e);
                    return;
                }
            },
        };
        let r = self.k.jobs.live(id);
        r.pod = Some(p);
        r.opened_at = opened_at;
        if let Some(o) = &mut self.obs {
            let pool = &self.k.pods[source].pools[k];
            o.bucket.replicas[source].pools[k].open.touch(
                self.k.now,
                pool.busy + pool.idle.len(),
                size,
            );
        }
        let network = conn.network_ms.sample(Self::mix(r.key ^ 3));
        self.later(self.k.now + network, Action::Deliver(id));
    }
    pub(super) fn release(&mut self, req: &Request, outcome: End) {
        let p = req.pod;
        match req.state {
            State::Running => {
                let i = p.unwrap();
                self.k.pods[i].busy -= 1;
                if !self.k.pods[i].waiting.is_empty() {
                    self.k.immediate.push_back(Action::Wake(i))
                }
            }
            State::Queued => {
                self.k.pods[p.unwrap()].waiting.remove(&req.ticket);
            }
            State::Pool => {
                let b = req.parent.unwrap();
                let src = b.source;
                self.k.pods[src].pools[b.call.connection]
                    .waiting
                    .remove(&req.ticket);
            }
            State::New | State::Transit => {}
        }
        if let Some((source, k)) = req.lease {
            let conn = &self.m.actors[self.k.pods[source].actor].connections[k];
            if let Some(dest) = p {
                if matches!(outcome, End::Deadline | End::Cancelled | End::Unavailable) {
                    self.close(dest);
                } else if conn
                    .pool
                    .max_lifetime_ms
                    .is_some_and(|age| self.k.now >= req.opened_at + age)
                {
                    self.k.pods[source].pools[k].retired += 1;
                    if let Some(o) = &mut self.obs {
                        o.bucket.replicas[source].pools[k].retired += 1;
                    }
                    self.close(dest);
                } else {
                    self.k.pods[source].pools[k].idle.put(
                        conn.pool,
                        dest,
                        req.opened_at,
                        self.k.now,
                    );
                }
            }
            let pool = &mut self.k.pods[source].pools[k];
            pool.busy -= 1;
            pool.full = pool.busy as u64 * 1_000_000 >= self.rules.pool * conn.pool.size as u64;
            if !pool.waiting.is_empty() {
                self.k.immediate.push_back(Action::WakePool(source, k))
            }
        }
    }
    pub(super) fn drain_pool(&mut self, source: usize, k: usize) {
        let spec = self.m.actors[self.k.pods[source].actor].connections[k].pool;
        while !self.session_budget_exceeded() {
            let pool = &mut self.k.pods[source].pools[k];
            if pool.busy >= spec.size {
                break;
            }
            let Some(id) = pop(&mut pool.waiting, spec.queue.discipline) else {
                break;
            };
            self.acquire(id, source, k)
        }
    }
    pub(super) fn drain_worker(&mut self, p: usize) -> Result<(), String> {
        let actor = self.k.pods[p].actor;
        while self.k.pods[p].busy < self.capacity(p) {
            self.guard()?;
            let Some(id) = pop(
                &mut self.k.pods[p].waiting,
                self.m.actors[actor].queue.discipline,
            ) else {
                break;
            };
            self.admit(id, p);
        }
        Ok(())
    }
    pub(super) fn grant_waiters(&mut self) -> Result<(), String> {
        for e in &self.s.events {
            if (self.k.now == e.end_ms || self.k.now == e.start_ms)
                && matches!(e.effect, Effect::Workers(_))
            {
                for i in 0..self.m.actors[e.actor].replicas {
                    self.drain_worker(self.k.bases[e.actor] + i)?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn deliver(&mut self, id: Id) -> Result<(), String> {
        let Some(req) = self.k.jobs.get(id) else {
            return Ok(());
        };
        let p = req.pod.unwrap();
        if self.probe.is_some() {
            self.k.jobs.live(id).timing.arrived = self.k.now;
        }
        let actor = self.k.pods[p].actor;
        if self.unavailable(actor) > self.k.pods[p].number {
            self.end(id, End::Unavailable);
            return Ok(());
        }
        self.drain_worker(p)?;
        if self.k.pods[p].busy < self.capacity(p) {
            self.admit(id, p)
        } else if self.k.pods[p].waiting.len() < self.m.actors[actor].queue.capacity {
            self.k.enqueued += 1;
            self.k.pods[p].waiting.insert(self.k.enqueued, id);
            self.k.jobs.live(id).ticket = self.k.enqueued;
            self.k.jobs.live(id).state = State::Queued;
        } else {
            self.end(id, End::QueueFull)
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swapping_pool_and_open_ordinal_does_not_duplicate_a_routing_stream() {
        for seed in [0, 1, 6, u64::MAX] {
            for i in 1..16 {
                assert_ne!(endpoint_draw(seed, i, i + 1), endpoint_draw(seed, i + 1, i));
                assert_ne!(endpoint_draw(seed, i, i), endpoint_draw(seed, i + 1, i + 1));
            }
        }
    }
}
