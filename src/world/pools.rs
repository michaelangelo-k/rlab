//! Sessions can outlive individual attempts. Keep return order separate from
//! creation order: reusing an old session resets its idle timer, never its age.
use super::*;
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
struct Session {
    destination: usize,
    opened_at: Tick,
    idle_since: Tick,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Idle {
    sequence: u64,
    by_return: BTreeMap<u64, Session>,
    by_expiry: BTreeSet<(Tick, u64)>,
}

impl Idle {
    pub(super) fn len(&self) -> usize {
        self.by_return.len()
    }
    pub(super) fn destinations(&self) -> impl Iterator<Item = usize> + '_ {
        self.by_return.values().map(|s| s.destination)
    }
    pub(super) fn put(&mut self, pool: Pool, dest: usize, opened_at: Tick, now: Tick) {
        self.sequence += 1;
        if let Some(age) = pool.max_lifetime_ms {
            self.by_expiry.insert((opened_at + age, self.sequence));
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
        if let Some(age) = pool.max_lifetime_ms {
            let removed = self.by_expiry.remove(&(session.opened_at + age, key));
            debug_assert!(removed);
        }
        session
    }
    pub(super) fn take(&mut self, pool: Pool) -> Option<(usize, Tick)> {
        let key = match pool.reuse {
            Discipline::Fifo => self.by_return.first_key_value(),
            Discipline::Lifo => self.by_return.last_key_value(),
        }?;
        let session = self.remove(pool, *key.0);
        Some((session.destination, session.opened_at))
    }
    fn expire_one(&mut self, pool: Pool, busy: usize, now: Tick) -> Option<usize> {
        if let Some(&(expiry, key)) = self.by_expiry.first()
            && now >= expiry
        {
            return Some(self.remove(pool, key).destination);
        }
        let idle_limit = pool.idle_timeout_ms?;
        if pool.idle_eviction == IdleEviction::Excess && self.len() + busy <= pool.min_size {
            return None;
        }
        let (&key, session) = self.by_return.first_key_value()?;
        if now < session.idle_since + idle_limit {
            return None;
        }
        Some(self.remove(pool, key).destination)
    }
}

impl World<'_> {
    pub(super) fn session_budget_exceeded(&self) -> bool {
        self.k.sessions > 2_000_000 || self.k.open_units > 100_000_000
    }

    pub(super) fn close(&mut self, dest: usize) {
        let pod = &mut self.k.pods[dest];
        pod.open -= 1;
        self.k.sessions -= 1;
        if let Some(cap) = self.m.actors[pod.actor].max_connections() {
            pod.high = pod.open as u64 * 1_000_000 >= cap as u64 * self.rules.database;
        }
    }

    pub(super) fn maintain_pools(&mut self) -> Result<(), String> {
        // Make all expired capacity visible before the first pool competes
        // for it. No session scan is needed on ticks without expirations.
        for i in 0..self.k.managed_pools.len() {
            let (src, k) = self.k.managed_pools[i];
            let spec = self.m.actors[self.k.pods[src].actor].connections[k].pool;
            loop {
                let p = &mut self.k.pods[src].pools[k];
                let Some(dest) = p.idle.expire_one(spec, p.busy, self.k.now) else {
                    break;
                };
                p.retired += 1;
                if let Some(o) = &mut self.obs {
                    o.bucket.replicas[src].pools[k].retired += 1;
                }
                self.close(dest);
            }
        }
        for i in 0..self.k.managed_pools.len() {
            let (src, k) = self.k.managed_pools[i];
            let spec = self.m.actors[self.k.pods[src].actor].connections[k].pool;
            loop {
                let p = &self.k.pods[src].pools[k];
                if p.busy + p.idle.len() >= spec.min_size {
                    break;
                }
                let session = self.open(src, k);
                self.guard()?;
                let p = &mut self.k.pods[src].pools[k];
                let Ok(dest) = session else {
                    // One failed warm open is enough to defer this pool to
                    // the next tick. No request or retry was consumed.
                    p.warm_failures += 1;
                    if let Some(o) = &mut self.obs {
                        o.bucket.replicas[src].pools[k].warm_failures += 1;
                    }
                    break;
                };
                p.idle.put(spec, dest, self.k.now, self.k.now);
                if let Some(o) = &mut self.obs {
                    o.bucket.replicas[src].pools[k].open.touch(
                        self.k.now,
                        p.busy + p.idle.len(),
                        spec.size,
                    );
                }
            }
        }
        Ok(())
    }
}
