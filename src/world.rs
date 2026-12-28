//! One clock for the whole simulation. A request is owned state, never a
//! task on the host's executor. Reusing an arena slot invalidates old timers.
use crate::input::*;
use crate::invariant::{self, Findings, Rules, Samples, Windows};
use crate::observation::{Observer, Trace, count};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

mod calls;
pub(crate) mod fanout;

const MAX_PENDING: usize = 2_000_000;
const MAX_LIVE: u64 = 10_000_000;
const MAX_STARTS: u64 = 10_000_000_000;
const MAX_SCANS: u64 = 100_000_000_000;
// Allow one stale timer per start even when most of the scan is live.
// Frame scans and cleanup have independent budgets.
const MAX_CALENDAR_SCANS: u64 = 4 * MAX_STARTS;

// Small ordinals have a compact representation.
// Streams use at most 12 bits. A full day at peak rate takes 37 bits.
// The two encodings occupy disjoint ranges.
fn root_key(seed: u64, stream: usize, ordinal: u64) -> u64 {
    let path = if ordinal <= u32::MAX as u64 {
        ((stream as u64) << 32) | ordinal
    } else {
        1 << 63 | ((stream as u64) << 40) | ordinal
    };
    World::mix(seed ^ World::mix(path))
}
mod pools;
mod report;
mod routing;
pub use report::Report;

type Tick = u64;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Id {
    slot: usize,
    serial: u64,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Destination {
    // The branch already consumed its immutable launch policy.
    target: usize,
    connection: usize,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Branch {
    parent: Id,
    source: usize,
    step: usize,
    slot: usize,
    copy: usize,
    call: Destination,
    attempt: usize,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
enum State {
    New,
    Pool,
    Transit,
    Queued,
    Running,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Detached {
    since: Tick,
    cancel_at: Option<Tick>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Progress {
    first_slot: usize,
    outstanding: usize,
    blocked_by: usize,
}
#[derive(Debug, Serialize, Deserialize)]
struct Request {
    id: Id,
    ticket: u64,
    parent: Option<Branch>,
    root: u64,
    key: u64,
    route: usize,
    start: Tick,
    deadline: Option<Tick>,
    receiver_deadline: Option<Tick>,
    detached: Option<Detached>,
    pod: Option<usize>,
    lease: Option<(usize, usize)>,
    opened_at: Tick,
    state: State,
    timing: crate::calibration::Clock,
    local_done: bool,
    children: Vec<Option<Id>>,
    steps: Vec<Progress>,
    remaining: usize,
}
#[derive(Default, Serialize, Deserialize)]
struct Arena {
    slots: Vec<Option<Request>>,
    free: Vec<usize>,
    serial: u64,
    active: u64,
    peak: u64,
}
impl Arena {
    fn check_budget(&self, now: Tick) -> Result<(), String> {
        if self.active >= MAX_LIVE {
            return Err(budget("live operations", self.active, MAX_LIVE - 1, now));
        }
        if self.serial >= MAX_STARTS {
            return Err(budget("starts", self.serial, MAX_STARTS - 1, now));
        }
        Ok(())
    }

    fn get(&self, id: Id) -> Option<&Request> {
        self.slots.get(id.slot)?.as_ref().filter(|r| r.id == id)
    }
    fn live(&mut self, id: Id) -> &mut Request {
        let r = self.slots[id.slot].as_mut().expect("live request");
        assert_eq!(r.id, id);
        r
    }
    fn insert(
        &mut self,
        route: usize,
        start: u64,
        deadline: Option<u64>,
        parent: Option<Branch>,
    ) -> Id {
        let slot = self.free.pop().unwrap_or_else(|| {
            self.slots.push(None);
            self.slots.len() - 1
        });
        self.serial += 1;
        self.active += 1;
        self.peak = self.peak.max(self.active);
        let id = Id {
            slot,
            serial: self.serial,
        };
        let root = parent.map_or(id.serial, |b| self.get(b.parent).unwrap().root);
        self.slots[slot] = Some(Request {
            ticket: 0,
            id,
            parent,
            root,
            key: 0,
            route,
            start,
            deadline,
            receiver_deadline: None,
            detached: None,
            pod: None,
            lease: None,
            opened_at: 0,
            state: State::New,
            timing: Default::default(),
            local_done: false,
            children: vec![],
            steps: vec![],
            remaining: 0,
        });
        id
    }
    fn take(&mut self, id: Id) -> Option<Request> {
        self.get(id)?;
        self.free.push(id.slot);
        self.active -= 1;
        self.slots[id.slot].take()
    }
}
#[derive(Default, Serialize, Deserialize)]
struct Resolver {
    until: Tick,
    first: usize,
}
#[derive(Default, Serialize, Deserialize)]
struct Router {
    cursor: u64,
    resolver: Resolver,
}
impl Router {
    fn round_robin(&mut self, replicas: usize) -> usize {
        // A stream can submit more than 2^32 requests on a 32-bit host.
        let index = (self.cursor % replicas as u64) as usize;
        self.cursor += 1;
        index
    }
}
#[derive(Default, Serialize, Deserialize)]
struct PoolState {
    busy: usize,
    idle: pools::Idle,
    retired: u64,
    warm_failures: u64,
    waiting: BTreeMap<u64, Id>,
    router: Router,
    peak: usize,
    full: bool,
    queue_ticks: u64,
}
#[derive(Serialize, Deserialize)]
struct Replica {
    sampled: bool,
    actor: usize,
    number: usize,
    busy: usize,
    peak: usize,
    waiting: BTreeMap<u64, Id>,
    pools: Vec<PoolState>,
    open: usize,
    peak_open: usize,
    high: bool,
    worker_ticks: u64,
    queue_ticks: u64,
}
#[derive(Clone, Copy, Serialize, Deserialize)]
enum Action {
    Wake(usize),
    WakePool(usize, usize),
    Launch(Branch),
    Deliver(Id),
    Work(Id),
}
#[derive(Clone, Copy, Serialize, Deserialize)]
enum Timer {
    Expire(Id),
    Cancel(Id),
    AcquireTimeout(Id),
}
#[derive(Default, Serialize, Deserialize)]
struct Frame {
    expiry: Vec<Timer>,
    ready: Vec<Action>,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum End {
    Success,
    Http4xx,
    Http5xx,
    Deadline,
    PoolTimeout,
    PoolFull,
    QueueFull,
    ConnectionLimit,
    Unavailable,
    Downstream,
    Cancelled,
}
impl End {
    fn label(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Http4xx => "4xx",
            Self::Http5xx => "5xx",
            Self::Deadline => "deadline",
            Self::PoolTimeout => "acquire_timeout",
            Self::PoolFull => "pool_full",
            Self::QueueFull => "queue_full",
            Self::ConnectionLimit => "connection_limit",
            Self::Unavailable => "unavailable",
            Self::Downstream => "downstream",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Stat {
    samples: Samples,
    detached: u64,
    detached_ms: u64,
    reasons: BTreeMap<String, u64>,
    submitted: u64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Kernel {
    pub now: Tick,
    sampled: Vec<usize>,
    pods: Vec<Replica>,
    bases: Vec<usize>,
    ingress: Vec<Router>,
    effects: Vec<Option<Effect>>,
    jobs: Arena,
    clock: BTreeMap<Tick, Frame>,
    immediate: VecDeque<Action>,
    enqueued: u64,
    sessions: usize,
    open_units: u64,
    managed_pools: Vec<(usize, usize)>,
    scheduled: usize,
    #[serde(default)]
    scanned_timers: u64,
    reserved: usize,
    requests: u64,
    failed_requests: u64,
    returned: u64,
    work_area: u128,
    lifetime: u128,
    rates: Vec<(u64, u64)>,
    ordinals: Vec<u64>,
    stats: Vec<Stat>,
    windows: Windows,
    findings: Findings,
}

impl Kernel {
    // The operation serial increases even when the arena reuses a slot.
    // An ingress request takes its own operation serial as its root.
    pub(crate) fn precedes_request(&self, root: u64) -> bool {
        self.jobs.serial < root
    }
}

struct World<'a> {
    m: &'a Model,
    s: &'a Scenario,
    rules: &'a Rules,
    k: Kernel,
    obs: Option<&'a mut Observer>,
    probe: Option<&'a mut crate::calibration::Probe>,
    replay: Option<Tick>,
    changes: VecDeque<String>,
}

pub(crate) fn execute(
    m: &Model,
    s: &Scenario,
    rules: &Rules,
    replay: Option<u64>,
    resume: Option<Kernel>,
    observer: Option<&mut Observer>,
    before: impl FnMut(&Kernel, Option<&mut Observer>) -> Result<(), String>,
) -> Result<Report, String> {
    run(m, s, rules, replay, resume, observer, None, before)
}

pub(crate) fn profile(
    m: &Model,
    s: &Scenario,
    rules: &Rules,
    probe: &mut crate::calibration::Probe,
    tick: impl Fn(u64) -> Result<(), String>,
) -> Result<Report, String> {
    run(m, s, rules, None, None, None, Some(probe), |k, _| {
        tick(k.now)
    })
}

#[allow(clippy::too_many_arguments)]
fn run(
    m: &Model,
    s: &Scenario,
    rules: &Rules,
    replay: Option<u64>,
    resume: Option<Kernel>,
    observer: Option<&mut Observer>,
    probe: Option<&mut crate::calibration::Probe>,
    mut before: impl FnMut(&Kernel, Option<&mut Observer>) -> Result<(), String>,
) -> Result<Report, String> {
    let cost: u64 = m
        .actors
        .iter()
        .map(|a| (a.replicas * (a.connections.len() + 1)) as u64)
        .sum::<u64>()
        + s.workload.len() as u64
        + 2 * s.events.len() as u64;
    let k = if let Some(k) = resume {
        k
    } else {
        let mut pods = vec![];
        let mut bases = vec![];
        let mut managed_pools = vec![];
        for (actor, spec) in m.actors.iter().enumerate() {
            bases.push(pods.len());
            for number in 0..spec.replicas {
                for (k, conn) in spec.connections.iter().enumerate() {
                    let p = conn.pool;
                    if p.min_size > 0 || p.idle_timeout_ms.is_some() || p.max_lifetime_ms.is_some()
                    {
                        managed_pools.push((pods.len(), k));
                    }
                }
                pods.push(Replica {
                    sampled: false,
                    actor,
                    number,
                    busy: 0,
                    peak: 0,
                    waiting: BTreeMap::new(),
                    pools: spec
                        .connections
                        .iter()
                        .map(|_| PoolState::default())
                        .collect(),
                    open: 0,
                    peak_open: 0,
                    high: false,
                    worker_ticks: 0,
                    queue_ticks: 0,
                });
            }
        }
        Kernel {
            sampled: vec![],
            now: 0,
            pods,
            bases,
            ingress: m.actors.iter().map(|_| Router::default()).collect(),
            effects: vec![None; m.actors.len()],
            jobs: Arena::default(),
            clock: BTreeMap::new(),
            immediate: VecDeque::new(),
            scheduled: 0,
            scanned_timers: 0,
            reserved: 0,
            enqueued: 0,
            sessions: 0,
            open_units: 0,
            managed_pools,
            requests: 0,
            failed_requests: 0,
            returned: 0,
            work_area: 0,
            lifetime: 0,
            rates: vec![(0, 0); s.workload.len()],
            ordinals: vec![0; s.workload.len()],
            stats: m.routes.iter().map(|_| Stat::default()).collect(),
            windows: Windows::new(rules),
            findings: invariant::static_checks(m, s)?,
        }
    };
    let mut world = World {
        m,
        s,
        rules,
        k,
        replay,
        obs: observer,
        probe,
        changes: VecDeque::new(),
    };
    loop {
        if world.k.now.saturating_mul(cost) > MAX_SCANS {
            return Err("frame scan budget exceeded. Reduce duration or replica count".into());
        }
        before(&world.k, world.obs.as_deref_mut())?;
        let initial = world.k.findings.occurrences;
        world.tick()?;
        let mut request_complete = false;
        if let Some(obs) = &mut world.obs {
            obs.bucket.violations += world.k.findings.occurrences - initial;
            obs.bucket.end = world.k.now + 1;
            obs.bucket
                .live
                .sample(world.k.now, world.k.jobs.active as usize, None);
            if obs.events.len() > 200_000 {
                return Err("event buffer exceeded 200000 records in a tick".into());
            }
            if let Some(trace) = &obs.trace {
                if obs.events.len() > Trace::MAX_EVENTS {
                    return Err(format!(
                        "request inspection exceeds {} events",
                        Trace::MAX_EVENTS
                    ));
                }
                request_complete = trace.complete();
            }
        }
        world.k.findings.check_limit(0)?;
        if world.k.windows.over_budget() {
            return Err("over 500000 populated objective windows. Use longer windows".into());
        }
        if replay.is_some_and(|until| until == world.k.now || request_complete) {
            break;
        }
        if world.k.now + 1 >= s.duration_ms && world.k.jobs.active == 0 {
            if replay.is_some() {
                return Err(format!(
                    "replay tick beyond end of scenario at {}ms",
                    world.k.now
                ));
            }
            let mut retained = vec![0usize; world.k.pods.len()];
            for pool in world.k.pods.iter().flat_map(|p| &p.pools) {
                for pod in pool.idle.destinations() {
                    retained[pod] += 1;
                }
            }
            if world.k.sessions != retained.iter().sum::<usize>()
                || world
                    .k
                    .pods
                    .iter()
                    .zip(retained)
                    .any(|(p, count)| p.open != count)
                || world.k.returned != world.k.requests
                || world.k.reserved != 0
                || world.k.work_area != world.k.lifetime
                || world.k.pods.iter().any(|r| {
                    r.busy != 0
                        || !r.waiting.is_empty()
                        || r.pools.iter().any(|p| p.busy != 0 || !p.waiting.is_empty())
                })
            {
                return Err("engine accounting failed after drain".into());
            }
            break;
        }
        world.k.now += 1;
        if world.k.now > s.duration_ms + 86_400_000 {
            return Err("drain exceeded 24h".into());
        }
    }
    let report = world.report();
    // Closing a user window can introduce new keys after the final tick.
    // Reject them before a recorder publishes the file.
    report.findings.check_limit(0)?;
    Ok(report)
}

impl World<'_> {
    fn branch_key(parent: u64, b: Branch) -> u64 {
        Self::mix(parent ^ branch_salt(b.step, b.copy, b.attempt))
    }
    fn mix(mut v: u64) -> u64 {
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
        v ^ (v >> 31)
    }
    fn note(&mut self, msg: impl FnOnce() -> String) {
        if self.replay == Some(self.k.now) && self.changes.len() < 12 {
            self.changes.push_back(msg())
        }
    }
    fn later(&mut self, when: u64, action: Action) {
        if when == self.k.now {
            self.k.immediate.push_back(action);
            return;
        }
        self.k.scheduled += 1;
        let frame = self.k.clock.entry(when).or_default();
        frame.ready.push(action);
    }
    fn timer(&mut self, when: Tick, timer: Timer) {
        debug_assert!(when > self.k.now);
        self.k.scheduled += 1;
        self.k.clock.entry(when).or_default().expiry.push(timer);
    }
    fn tick(&mut self) -> Result<(), String> {
        for e in &self.s.events {
            if e.end_ms == self.k.now {
                self.k.effects[e.actor] = None
            }
        }
        for e in &self.s.events {
            if e.start_ms == self.k.now {
                self.k.effects[e.actor] = Some(e.effect)
            }
        }
        let frame = self.k.clock.remove(&self.k.now).unwrap_or_default();
        self.k.scheduled -= frame.ready.len() + frame.expiry.len();
        // Remove all expiring requests before any newly freed permit is granted.
        for action in frame.expiry {
            match action {
                Timer::Expire(id) => self.disconnect(id, End::Deadline),
                Timer::Cancel(id) => self.end(id, End::Cancelled),
                Timer::AcquireTimeout(id)
                    if self
                        .k
                        .jobs
                        .get(id)
                        .is_some_and(|r| matches!(r.state, State::Pool)) =>
                {
                    self.end(id, End::PoolTimeout)
                }
                _ => {}
            }
        }
        self.maintain_pools()?;
        self.k.immediate.extend(frame.ready);
        self.settle()?;
        self.grant_waiters()?;
        self.settle()?;
        self.inject()?;
        self.sample_resources();
        self.k.work_area += self.k.jobs.active as u128;
        Ok(())
    }
    fn settle(&mut self) -> Result<(), String> {
        while let Some(action) = self.k.immediate.pop_front() {
            self.guard()?;
            match action {
                Action::Wake(i) => self.drain_worker(i)?,
                Action::WakePool(i, k) => self.drain_pool(i, k),
                Action::Launch(branch) => self.launch(branch),
                Action::Deliver(id) => self.deliver(id)?,
                Action::Work(id) => {
                    if let Some(r) = self.k.jobs.get(id) {
                        if r.remaining == 0 {
                            self.end(id, End::Success)
                        } else {
                            self.k.jobs.live(id).local_done = true
                        }
                    }
                }
            }
        }
        self.guard()
    }
    // A scheduled expiry can outlive its request by minutes. Reclaim
    // only provably stale generations. Preserve the order of every survivor,
    // including multiple expiries due on the same tick.
    #[cold]
    fn reclaim(&mut self) -> Result<(), String> {
        let k = &mut self.k;
        // Bound repeated scans under churn independently of the size limit.
        k.scanned_timers += k.scheduled as u64;
        if k.scanned_timers > MAX_CALENDAR_SCANS {
            return Err(budget(
                "calendar scan units",
                k.scanned_timers,
                MAX_CALENDAR_SCANS,
                k.now,
            ));
        }
        k.clock.retain(|_, frame| {
            let old = frame.expiry.len() + frame.ready.len();
            frame.expiry.retain(|timer| {
                let id = match timer {
                    Timer::Expire(id) | Timer::Cancel(id) | Timer::AcquireTimeout(id) => *id,
                };
                k.jobs.get(id).is_some()
            });
            frame.ready.retain(|action| match action {
                Action::Work(id) | Action::Deliver(id) => k.jobs.get(*id).is_some(),
                Action::Launch(b) => k.jobs.get(b.parent).is_some(),
                Action::Wake(_) | Action::WakePool(_, _) => true,
            });
            let left = frame.expiry.len() + frame.ready.len();
            k.scheduled -= old - left;
            if left > 0 && left < old / 2 {
                frame.expiry.shrink_to_fit();
                frame.ready.shrink_to_fit();
            }
            left > 0
        });
        Ok(())
    }
    fn guard(&mut self) -> Result<(), String> {
        if self.session_budget_exceeded() {
            return Err(format!(
                "connection budget exhausted at {}ms ({} sessions, {} routing units). Reduce pool sizes or churn",
                self.k.now, self.k.sessions, self.k.open_units
            ));
        }
        self.k.jobs.check_budget(self.k.now)?;
        if self.k.reserved > MAX_PENDING {
            return Err(budget(
                "answer slots",
                self.k.reserved as u64,
                MAX_PENDING as u64,
                self.k.now,
            ));
        }
        if self.k.scheduled + self.k.immediate.len() > MAX_PENDING {
            self.reclaim()?;
            let pending = self.k.scheduled + self.k.immediate.len();
            if pending > MAX_PENDING {
                return Err(budget(
                    "pending actions",
                    pending as u64,
                    MAX_PENDING as u64,
                    self.k.now,
                ));
            }
        }
        Ok(())
    }
    fn inject(&mut self) -> Result<(), String> {
        for (i, w) in self.s.workload.iter().enumerate() {
            if !(w.start_ms..w.end_ms).contains(&self.k.now) {
                continue;
            }
            if (self.k.now - w.start_ms).is_multiple_of(w.window_ms) {
                // Changing a retry policy may consume different numbers of
                // draws. Offered traffic must stay independent of that choice.
                let draw = if w.rps.is_fixed() {
                    0
                } else {
                    let window = (self.k.now - w.start_ms) / w.window_ms;
                    Self::mix(self.s.seed ^ Self::mix(((i as u64) << 32) | window).wrapping_add(1))
                };
                self.k.rates[i].0 = w.rps.sample(draw);
            }
            let (rate, carry) = self.k.rates[i];
            let count = (carry + rate) / 1000;
            self.k.rates[i].1 = (carry + rate) % 1000;
            for _ in 0..count {
                self.guard()?;
                self.k.requests += 1;
                let id = self.start(w.entry, w.deadline_ms.map(|ms| self.k.now + ms), None);
                let key = root_key(self.s.seed, i, self.k.ordinals[i]);
                let request = self.k.jobs.live(id);
                request.key = key;
                if self.s.timing.is_some() {
                    request.timing.draw = Self::mix(key ^ 1);
                }
                self.k.ordinals[i] += 1;
                let actor = self.m.routes[w.entry].actor;
                let n = self.m.actors[actor].replicas;
                let first = self.unavailable(actor);
                if n == first {
                    self.end(id, End::Unavailable);
                    continue;
                }
                let router = &mut self.k.ingress[actor];
                let pod = self.k.bases[actor] + first + router.round_robin(n - first);
                self.k.jobs.live(id).pod = Some(pod);
                self.k.immediate.push_back(Action::Deliver(id));
            }
        }
        self.settle()
    }
    fn start(&mut self, route: usize, deadline: Option<u64>, b: Option<Branch>) -> Id {
        let id = self.k.jobs.insert(route, self.k.now, deadline, b);
        if let Some(branch) = b {
            let path = Self::branch_key(self.k.jobs.get(branch.parent).unwrap().key, branch);
            self.k.jobs.live(id).key = path;
            if let Some(fit) = &self.s.timing {
                let parent = self.k.jobs.get(branch.parent).unwrap();
                let draw = fit.correlation.child(
                    parent.timing.draw,
                    Self::mix(path ^ 1),
                    branch.slot,
                    branch.attempt,
                );
                self.k.jobs.live(id).timing.draw = draw;
            }
        }
        let visible = match b {
            None => self.m.routes[route].on_disconnect == Disconnect::Cancel,
            Some(branch) => {
                self.m.actors[self.k.pods[branch.source].actor].connections[branch.call.connection]
                    .propagate_deadline
            }
        };
        if visible {
            self.k.jobs.live(id).receiver_deadline = deadline;
        }
        self.k.stats[route].submitted += 1;
        if let Some(o) = &mut self.obs {
            let retry = b.is_some_and(|x| x.attempt > 1);
            o.bucket.routes[route].started += 1;
            o.bucket.routes[route].retries += u64::from(retry);
            o.bucket.initial += u64::from(!retry);
            o.bucket.requests += u64::from(b.is_none());
            if retry || o.detailed {
                let root = self.k.jobs.get(id).unwrap().root;
                if let Some(t) = o.trace.as_mut().filter(|t| t.root == root) {
                    t.start(
                        id.serial,
                        b.map(|b| b.parent.serial),
                        b.map_or(1, |b| b.attempt),
                    );
                }
                o.event(
                    self.m,
                    self.k.now,
                    route,
                    if retry { "retry" } else { "start" },
                    id.serial,
                    root,
                );
            }
        }
        if let Some(t) = deadline {
            self.timer(t, Timer::Expire(id))
        }
        id
    }
}

#[cold]
fn budget(resource: &str, count: u64, limit: u64, now: u64) -> String {
    format!("simulation budget exhausted at {now}ms: {resource} {count} exceeds {limit}")
}

fn branch_salt(step: usize, copy: usize, attempt: usize) -> u64 {
    World::mix(1 + ((step as u64) << 40) + ((copy as u64) << 8) + attempt as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_and_cumulative_limits_are_exclusive() {
        // Check the counters without allocating ten million requests.
        let mut jobs = Arena {
            active: 9_999_999,
            serial: 9_999_999_999,
            ..Default::default()
        };
        jobs.check_budget(10).unwrap();
        jobs.active += 1;
        assert_eq!(
            jobs.check_budget(11).unwrap_err(),
            "simulation budget exhausted at 11ms: live operations 10000000 exceeds 9999999"
        );
        jobs.active -= 1;
        jobs.serial += 1;
        assert_eq!(
            jobs.check_budget(12).unwrap_err(),
            "simulation budget exhausted at 12ms: starts 10000000000 exceeds 9999999999"
        );
    }

    #[test]
    fn round_robin_continues_across_the_32_bit_boundary() {
        let mut router = Router {
            cursor: 4_294_967_295,
            ..Default::default()
        };
        assert_eq!(std::array::from_fn(|_| router.round_robin(3)), [0, 1, 2]);
    }

    #[test]
    fn high_ordinals_do_not_overwrite_the_stream() {
        let mut draws = std::collections::BTreeSet::new();
        for stream in [0, 1, 2, 4095] {
            for ordinal in [0, 1, 1u64 << 32, (1 << 32) + 1, 86_400_000_000] {
                assert!(draws.insert(root_key(42, stream, ordinal)));
            }
        }
    }
}
