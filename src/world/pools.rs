//! Sessions can outlive individual attempts. Keep return order separate from
//! creation order: reusing an old session resets its idle timer, never its age.
use super::*;
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
struct Session {
    destination: usize,
    opened_at: Time,
    idle_since: Time,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Idle {
    sequence: u64,
    by_return: BTreeMap<u64, Session>,
    by_expiry: BTreeSet<(Time, u64)>,
    by_endpoint: BTreeMap<usize, BTreeSet<u64>>,
}

impl Idle {
    pub(super) fn len(&self) -> usize {
        self.by_return.len()
    }
    pub(super) fn destinations(&self) -> impl Iterator<Item = usize> + '_ {
        self.by_return.values().map(|s| s.destination)
    }
    pub(super) fn put(&mut self, conn: &Connection, dest: usize, opened_at: Time, now: Time) {
        let pool = conn.pool;
        self.sequence += 1;
        if conn.balance == Balance::LeastOutstandingRequests {
            self.by_endpoint
                .entry(dest)
                .or_default()
                .insert(self.sequence);
        }
        if let Some(expiry) = pool
            .max_lifetime_ps
            .and_then(|age| opened_at.checked_add(age))
        {
            self.by_expiry.insert((expiry, self.sequence));
        }
        self.by_return.insert(
            self.sequence,
            Session {
                destination: dest,
                opened_at,
                idle_since: now,
            },
        );
    }
    fn remove(&mut self, pool: Pool, key: u64) -> Session {
        let session = self.by_return.remove(&key).expect("indexed session");
        if let Some(keys) = self.by_endpoint.get_mut(&session.destination) {
            keys.remove(&key);
            if keys.is_empty() {
                self.by_endpoint.remove(&session.destination);
            }
        }
        if let Some(expiry) = pool
            .max_lifetime_ps
            .and_then(|age| session.opened_at.checked_add(age))
        {
            let removed = self.by_expiry.remove(&(expiry, key));
            debug_assert!(removed);
        }
        session
    }
    pub(super) fn endpoints(&self) -> impl Iterator<Item = usize> + '_ {
        self.by_endpoint.keys().copied()
    }
    pub(super) fn take_at(&mut self, pool: Pool, dest: usize) -> Option<(usize, Time)> {
        let keys = self.by_endpoint.get(&dest)?;
        let key = match pool.reuse {
            Discipline::Fifo => keys.first(),
            Discipline::Lifo => keys.last(),
        }?;
        let session = self.remove(pool, *key);
        Some((dest, session.opened_at))
    }
    pub(super) fn take(&mut self, pool: Pool) -> Option<(usize, Time)> {
        let key = match pool.reuse {
            Discipline::Fifo => self.by_return.first_key_value(),
            Discipline::Lifo => self.by_return.last_key_value(),
        }?;
        let session = self.remove(pool, *key.0);
        Some((session.destination, session.opened_at))
    }
    fn expire_one(&mut self, pool: Pool, busy: usize, now: Time) -> Option<usize> {
        if let Some(&(expiry, key)) = self.by_expiry.first()
            && now >= expiry
        {
            return Some(self.remove(pool, key).destination);
        }
        let idle_limit = pool.idle_timeout_ps?;
        if pool.idle_eviction == IdleEviction::Excess && self.len() + busy <= pool.min_size {
            return None;
        }
        let (&key, session) = self.by_return.first_key_value()?;
        if now - session.idle_since < idle_limit {
            return None;
        }
        Some(self.remove(pool, key).destination)
    }
}

impl PoolState {
    // At most one future maintenance entry per pool. Refreshing a connection
    // removes its obsolete alarm instead of retaining a timer per request.
    pub(super) fn reschedule(
        &mut self,
        calendar: &mut BTreeSet<(Time, usize, usize)>,
        now: Time,
        source: usize,
        k: usize,
        spec: Pool,
    ) -> Result<(), String> {
        if self.next_service.is_none()
            && spec.min_size == 0
            && spec.idle_timeout_ps.is_none()
            && spec.max_lifetime_ps.is_none()
        {
            return Ok(());
        }
        let mut next = self.idle.by_expiry.first().map(|(at, _)| *at);
        let count = self.busy + self.idle.len();
        if (spec.idle_eviction == IdleEviction::All || count > spec.min_size)
            && let Some(delay) = spec.idle_timeout_ps
            && let Some((_, session)) = self.idle.by_return.first_key_value()
            && let Some(expiry) = session.idle_since.checked_add(delay)
        {
            next = Some(next.map_or(expiry, |other| other.min(expiry)));
        }
        if count < spec.min_size {
            let retry = self
                .retry_at
                .filter(|&t| t > now)
                .unwrap_or(now.checked_add(MS).ok_or("pool refill time overflow")?);
            self.retry_at = Some(retry);
            next = Some(next.map_or(retry, |other| other.min(retry)));
        } else {
            self.retry_at = None;
        }
        if let Some(at) = &mut next
            && *at <= now
        {
            // Increasing pool size can expose a previously protected,
            // already idle session. Retire it at the next representable instant.
            *at = now.checked_add(1).ok_or("idle eviction overflow")?;
        }
        if self.next_service != next {
            if let Some(t) = self.next_service {
                calendar.remove(&(t, source, k));
            }
            if let Some(t) = next {
                calendar.insert((t, source, k));
            }
            self.next_service = next;
        }
        Ok(())
    }
}

impl World<'_> {
    pub(super) fn idle_sessions_reconciled(&self) -> bool {
        let mut retained = vec![(0usize, 0usize); self.k.pods.len()];
        let mut idle = 0;
        for pod in &self.k.pods {
            for (pool, c) in pod.pools.iter().zip(&self.m.actors[pod.actor].connections) {
                idle += pool.idle.len();
                for dest in pool.idle.destinations() {
                    retained[dest].0 += 1;
                    retained[dest].1 += usize::from(c.protocol == Protocol::PostgresSimple);
                }
            }
        }
        self.k.sessions == idle
            && self
                .k
                .pods
                .iter()
                .zip(retained)
                .all(|(p, count)| (p.open, p.pg_sessions) == count)
    }
    pub(super) fn session_budget_exceeded(&self) -> bool {
        self.k.sessions > 2_000_000 || self.k.open_units > MAX_SCANS
    }

    pub(super) fn close(&mut self, dest: usize, protocol: Protocol) {
        self.k.sessions -= 1;
        self.k.change(dest);
        let pod = &mut self.k.pods[dest];
        pod.open -= 1;
        if protocol == Protocol::PostgresSimple {
            pod.pg_sessions -= 1;
            let cap = self.m.actors[pod.actor]
                .max_connections()
                .expect("server accepts queries");
            pod.high = pod.pg_sessions as u64 * 1_000_000 >= cap as u64 * self.rules.database;
        }
    }

    pub(super) fn maintain_pools(&mut self) -> Result<(), String> {
        // Release all expiring sessions before competing for new capacity.
        let mut due = vec![];
        while let Some(&(t, src, k)) = self.k.maintenance.first() {
            if t > self.k.now {
                break;
            }
            self.k.maintenance.pop_first();
            self.k.change_pool(src, k);
            self.k.pods[src].pools[k].next_service = None;
            let conn = &self.m.actors[self.k.pods[src].actor].connections[k];
            loop {
                let p = &mut self.k.pods[src].pools[k];
                let Some(dest) = p.idle.expire_one(conn.pool, p.busy, self.k.now) else {
                    break;
                };
                p.retired += 1;
                if let Some(o) = &mut self.obs {
                    o.bucket.replicas[src].pools[k].retired += 1;
                }
                self.close(dest, conn.protocol);
            }
            due.push((src, k));
        }
        for (src, k) in due {
            let conn = &self.m.actors[self.k.pods[src].actor].connections[k];
            let spec = conn.pool;
            if self.k.pods[src].pools[k]
                .retry_at
                .is_some_and(|t| t > self.k.now)
            {
                continue;
            }
            loop {
                let p = &self.k.pods[src].pools[k];
                if p.busy + p.idle.len() >= spec.min_size {
                    break;
                }
                let session = self.open(src, k, None);
                self.guard()?;
                let p = &mut self.k.pods[src].pools[k];
                let Ok(dest) = session else {
                    p.warm_failures += 1;
                    if let Some(o) = &mut self.obs {
                        o.bucket.replicas[src].pools[k].warm_failures += 1;
                    }
                    break;
                };
                p.idle.put(conn, dest, self.k.now, self.k.now);
                if let Some(o) = &mut self.obs {
                    let pool = &mut o.bucket.replicas[src].pools[k];
                    pool.idle.touch(self.k.now, p.idle.len(), spec.size);
                    pool.open
                        .touch(self.k.now, p.busy + p.idle.len(), spec.size);
                }
            }
        }
        Ok(())
    }
}
