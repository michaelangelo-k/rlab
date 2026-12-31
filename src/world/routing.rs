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
    counter_draw(World::mix(seed ^ pool), selection)
}

impl PoolState {
    // All policy inputs belong to this client. No access to the World,
    // a destination or any other client replica is necessary.
    pub(super) fn select(
        &mut self,
        policy: Balance,
        base: usize,
        eligible: std::ops::Range<usize>,
        dispatch: bool,
        draw: u64,
        visits: &mut u64,
    ) -> Result<usize, End> {
        *visits += 1;
        match policy {
            Balance::LeastOutstandingRequests => {
                self.router.cursor += 1;
                // A pinned idle session can still be dispatched when this
                // pool has no room to open further connections. Warm opens
                // have to use a current DNS answer.
                let pinned = self
                    .idle
                    .endpoints()
                    .filter(|p| dispatch && !eligible.contains(p));
                eligible
                    .clone()
                    .chain(pinned)
                    .min_by_key(|&p| {
                        *visits += 1;
                        (
                            self.outstanding.get(&p).copied().unwrap_or(0),
                            counter_draw(draw, (p - base) as u64),
                        )
                    })
                    .ok_or(End::Unavailable)
            }
            _ if eligible.is_empty() => Err(End::Unavailable),
            Balance::RoundRobin => Ok(eligible.start + self.router.round_robin(eligible.len())),
            Balance::Random => {
                self.router.cursor += 1;
                Ok(eligible.start + ((draw as u128 * eligible.len() as u128) >> 64) as usize)
            }
        }
    }

    pub(super) fn dispatched(&mut self, dest: usize) {
        *self.outstanding.entry(dest).or_default() += 1;
    }

    pub(super) fn returned(&mut self, dest: usize) {
        let count = self
            .outstanding
            .get_mut(&dest)
            .expect("one outcome per dispatched request");
        *count -= 1;
        if *count == 0 {
            self.outstanding.remove(&dest);
        }
    }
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
        let mut until = self.k.now.saturating_add(conn.timeout_ps);
        if conn.propagate_deadline {
            until = until.min(parent.receiver_deadline.unwrap_or(u64::MAX))
        }
        self.k.timer_coverage.calls[parent.route][branch.step] = true;
        let key = Self::branch_key(parent.key, branch);
        let id = self.start(
            branch.call.target,
            Some(until),
            Some(branch),
            parent.logical_root,
            key,
        );
        self.k.jobs.live(branch.parent).children[branch.slot] = Answer::InFlight(id);
        self.drain_pool(source, k);
        // An older waiter can fail synchronously during handoff. If it
        // shared this parent, fail-fast cancellation already closed us.
        if self.k.jobs.get(id).is_none() {
            return;
        }
        self.k.change_pool(source, k);
        let pool = &mut self.k.pods[source].pools[k];
        if pool.busy < conn.pool.size {
            self.acquire(id, source, k)
        } else if pool.waiting.len() < conn.pool.queue.capacity {
            self.k.enqueued += 1;
            pool.waiting.insert(self.k.enqueued, id);
            if let Some(o) = &mut self.obs {
                o.bucket.replicas[source].pools[k].waiting.touch(
                    self.k.now,
                    pool.waiting.len(),
                    conn.pool.queue.capacity,
                );
            }
            self.k.jobs.live(id).ticket = self.k.enqueued;
            self.k.jobs.live(id).state = State::Pool;
            self.timer(
                self.k.now.saturating_add(conn.pool.acquire_timeout_ps),
                Timer::AcquireTimeout(id),
            );
        } else {
            self.end(id, End::PoolFull)
        }
    }

    /// The client can observe DNS answers, its own connections and its
    /// outstanding calls. Only the destination decides whether to accept.
    fn choose(&mut self, source: usize, k: usize, dispatch: Option<u64>) -> Result<usize, End> {
        let conn = &self.m.actors[self.k.pods[source].actor].connections[k];
        let a = conn.target;
        let base = self.k.bases[a];
        let replicas = self.m.actors[a].replicas;
        let owner = self.k.pods[source].number;
        let pool = &self.k.pods[source].pools[k];
        let can_open = dispatch.is_none() || pool.busy + pool.idle.len() < conn.pool.size;
        if can_open && self.k.now >= pool.router.resolver.until {
            let first = self.unavailable(a);
            self.k.pods[source].pools[k].router.resolver = Resolver {
                first,
                until: self.k.now.saturating_add(conn.dns_ttl_ps.unwrap_or(0)),
            };
        }
        let pool = &mut self.k.pods[source].pools[k];
        let eligible = if can_open {
            base + pool.router.resolver.first..base + replicas
        } else {
            base..base
        };
        let draw = endpoint_draw(
            self.s.seed,
            counter_draw(conn.key, owner as u64),
            dispatch.unwrap_or(pool.router.cursor),
        );
        pool.select(
            conn.balance,
            base,
            eligible,
            dispatch.is_some(),
            draw,
            &mut self.k.open_units,
        )
    }

    pub(super) fn open(
        &mut self,
        source: usize,
        k: usize,
        selected: Option<usize>,
    ) -> Result<usize, End> {
        let p = match selected {
            Some(p) => p,
            None => self.choose(source, k, None)?,
        };
        let conn = &self.m.actors[self.k.pods[source].actor].connections[k];
        let a = conn.target;
        let spec = &self.m.actors[a];
        if p < self.k.bases[a] + self.unavailable(a) {
            return Err(End::Unavailable);
        }
        self.k.change(p);
        let pod = &mut self.k.pods[p];
        match conn.protocol {
            Protocol::Http1 => {}
            Protocol::PostgresSimple => {
                let cap = spec.max_connections().expect("validated postgres endpoint");
                if pod.pg_sessions >= cap {
                    if let Some(o) = &mut self.obs {
                        o.bucket.replicas[p].refused += 1;
                    }
                    return Err(End::ConnectionLimit);
                }
                if !pod.high
                    && (pod.pg_sessions + 1) as u64 * 1_000_000 >= self.rules.database * cap as u64
                {
                    pod.high = true;
                    self.k.findings.fail(
                        || crate::invariant::Builtin::Connections(spec.id.clone(), pod.number),
                        format!(
                            "database_connection_utilization {}-{}",
                            spec.name, pod.number
                        ),
                        Some(self.k.now),
                        || format!("{} of {cap} connections open", pod.pg_sessions + 1),
                    );
                }
                pod.pg_sessions += 1;
            }
        }
        self.k.sessions += 1;
        pod.open += 1;
        if let Some(o) = &mut self.obs {
            if let Some(c) = spec.max_connections()
                && conn.protocol == Protocol::PostgresSimple
            {
                o.bucket.replicas[p]
                    .open
                    .touch(self.k.now, pod.pg_sessions, c);
            }
            let r = &mut o.bucket.replicas[source].pools[k];
            r.opened += 1;
        }
        pod.peak_open = pod.peak_open.max(pod.pg_sessions);
        Ok(p)
    }
    fn acquire(&mut self, id: Id, source: usize, k: usize) {
        let src = &self.m.actors[self.k.pods[source].actor];
        let conn = &src.connections[k];
        let size = conn.pool.size;
        let number = self.k.pods[source].number;
        self.k.change_pool(source, k);
        let key = self.k.jobs.get(id).unwrap().key;
        let selected = if conn.balance == Balance::LeastOutstandingRequests
            || self.k.pods[source].pools[k].idle.len() == 0
        {
            self.choose(source, k, Some(key)).map(Some)
        } else {
            Ok(None)
        };
        let pool = &mut self.k.pods[source].pools[k];
        pool.busy += 1;
        if let Some(o) = &mut self.obs {
            let q = &mut o.bucket.replicas[source].pools[k];
            q.busy.touch(self.k.now, pool.busy, size);

            count(
                &mut q.acquire,
                self.k.now - self.k.jobs.get(id).unwrap().start,
            );
        }
        pool.peak = pool.peak.max(pool.busy);
        if !pool.full && pool.busy as u64 * 1_000_000 >= size as u64 * self.rules.pool {
            pool.full = true;
            self.k.findings.fail(
                || {
                    crate::invariant::Builtin::Pool(
                        src.id.clone(),
                        number,
                        conn.target_identity(self.m),
                    )
                },
                format!(
                    "connection_pool_utilization {}-{number} -> {}",
                    src.name,
                    conn.target_label(self.m)
                ),
                Some(self.k.now),
                || format!("{} of {size} leases in use", pool.busy),
            );
        }
        let r = self.k.jobs.live(id);
        r.lease = Some((source, k));
        r.state = State::Transit;
        let dest = match selected {
            Ok(p) => p,
            Err(e) => {
                self.end(id, e);
                return;
            }
        };
        let idle = match dest {
            Some(p) if conn.balance == Balance::LeastOutstandingRequests => {
                pool.idle.take_at(conn.pool, p)
            }
            _ => pool.idle.take(conn.pool),
        };
        if let Some(o) = &mut self.obs {
            o.bucket.replicas[source].pools[k].reused += u64::from(idle.is_some());
        }
        let (p, opened_at) = match idle {
            Some(session) => session,
            None => match self.open(source, k, dest) {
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
        self.k.pods[source].pools[k].dispatched(p);
        if let Some(o) = &mut self.obs {
            let pool = &self.k.pods[source].pools[k];
            o.bucket.replicas[source].pools[k].open.touch(
                self.k.now,
                pool.busy + pool.idle.len(),
                size,
            );
        }
        let network = conn.network_ps.sample(Self::mix(r.key ^ 3));
        self.later(self.k.now.saturating_add(network), Action::Deliver(id));
    }
    pub(super) fn release(&mut self, req: &Request, outcome: End) {
        let p = req.pod;
        match req.state {
            State::Running => {
                let i = p.unwrap();
                self.k.change(i);
                self.k.pods[i].busy -= 1;
                if !self.k.pods[i].waiting.is_empty() {
                    self.k.immediate.push_back(Action::Wake(i))
                }
            }
            State::Queued => {
                self.k.change(p.unwrap());
                self.k.pods[p.unwrap()].waiting.remove(&req.ticket);
            }
            State::Pool => {
                let b = req.parent.unwrap();
                let src = b.source;
                self.k.change_pool(src, b.call.connection);
                self.k.pods[src].pools[b.call.connection]
                    .waiting
                    .remove(&req.ticket);
            }
            State::New | State::Transit => {}
        }
        if let Some((source, k)) = req.lease {
            if let Some(dest) = p
                && req.detached.is_none()
            {
                self.k.pods[source].pools[k].returned(dest);
            }
            self.return_lease(source, k, p, req.opened_at, outcome);
        }
    }

    pub(super) fn return_lease(
        &mut self,
        source: usize,
        k: usize,
        p: Option<usize>,
        opened_at: Time,
        outcome: End,
    ) {
        self.k.change_pool(source, k);
        let conn = &self.m.actors[self.k.pods[source].actor].connections[k];
        if let Some(dest) = p {
            if matches!(outcome, End::Timeout | End::Cancelled | End::Unavailable) {
                self.close(dest, conn.protocol);
            } else if conn
                .pool
                .max_lifetime_ps
                .is_some_and(|age| self.k.now - opened_at >= age)
            {
                self.k.pods[source].pools[k].retired += 1;
                if let Some(o) = &mut self.obs {
                    o.bucket.replicas[source].pools[k].retired += 1;
                }
                self.close(dest, conn.protocol);
            } else {
                let idle = &mut self.k.pods[source].pools[k].idle;
                idle.put(conn, dest, opened_at, self.k.now);
                if let Some(o) = &mut self.obs {
                    o.bucket.replicas[source].pools[k].idle.touch(
                        self.k.now,
                        idle.len(),
                        conn.pool.size,
                    );
                }
            }
        }
        let pool = &mut self.k.pods[source].pools[k];
        pool.busy -= 1;
        pool.full = pool.busy as u64 * 1_000_000 >= self.rules.pool * conn.pool.size as u64;
        if !pool.waiting.is_empty() {
            self.k.immediate.push_back(Action::WakePool(source, k))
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
            self.admit(id, p)?;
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
            self.admit(id, p)?
        } else if self.k.pods[p].waiting.len() < self.m.actors[actor].queue.capacity {
            self.k.enqueued += 1;
            self.k.change(p);
            self.k.pods[p].waiting.insert(self.k.enqueued, id);
            if let Some(o) = &mut self.obs {
                o.bucket.replicas[p].queued.touch(
                    self.k.now,
                    self.k.pods[p].waiting.len(),
                    self.m.actors[actor].queue.capacity,
                );
            }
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
