//! One clock for the whole simulation. A request is owned state, never a
//! task on the host's executor. Reusing an arena slot invalidates old timers.
use crate::input::ms as milliseconds;
use crate::input::*;
use crate::invariant::{self, Findings, Rules, Samples, Windows};
use crate::observation::{Identity, Observer, Trace, count};
use crate::traffic::Arrivals;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod calls;
pub(crate) mod fanout;

const MAX_PENDING: usize = 2_000_000;
const MAX_LIVE: u64 = 10_000_000;
const MAX_STARTS: u64 = 10_000_000_000;
const MAX_SCANS: u64 = 100_000_000_000;
// Allow one stale timer per start even when most of the scan is live.
// Frame scans and cleanup have independent budgets.
const MAX_CALENDAR_SCANS: u64 = 4 * MAX_STARTS;

// Indexed SplitMix64. Advancing another stream never consumes this draw.
fn counter_draw(key: u64, n: u64) -> u64 {
    World::mix(key.wrapping_add(n.wrapping_mul(0x9e3779b97f4a7c15)))
}

// Even counters address individual arrivals, odd ones address rate windows.
pub(crate) fn root_key(seed: u64, stream: u64, ordinal: u64) -> u64 {
    counter_draw(World::mix(seed ^ stream), 2 * ordinal)
}

pub(crate) fn rate_draw(seed: u64, stream: u64, window: u64) -> u64 {
    counter_draw(World::mix(seed ^ stream), 2 * window + 1)
}
mod pools;
mod report;
mod routing;
pub use report::Report;

type Time = u64;

// A compiled scenario has <=4096 streams in stable ID order, and fewer
// than 2^48 operations. Paired joins use this injective address, never
// an arena slot or a random draw. Ordinals span all rate windows.
pub(crate) fn logical_root(stream: usize, ordinal: u64) -> u64 {
    ((stream as u64) << 48) | ordinal
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Id {
    slot: usize,
    serial: u64,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Destination {
    // The branch already consumed its immutable launch policy.
    key: u64,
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
    since: Time,
    cancel_at: Option<Time>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Progress {
    first_slot: usize,
    outstanding: usize,
    blocked_by: usize,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum Answer {
    // Keep the original copy ordinal while waiting on prerequisite calls.
    Selected(usize),
    InFlight(Id),
    Empty,
}
#[derive(Debug, Serialize, Deserialize)]
struct Request {
    id: Id,
    ticket: u64,
    parent: Option<Branch>,
    root: u64,
    logical_root: u64,
    key: u64,
    route: usize,
    start: Time,
    deadline: Option<Time>,
    receiver_deadline: Option<Time>,
    detached: Option<Detached>,
    pod: Option<usize>,
    lease: Option<(usize, usize)>,
    opened_at: Time,
    state: State,
    timing: crate::calibration::Clock,
    processing_complete: bool,
    children: Vec<Answer>,
    steps: Vec<Progress>,
    remaining: usize,
}
impl Request {
    fn identity(&self) -> Identity {
        Identity {
            operation: self.id.serial,
            root: self.root,
            key: self.key,
            logical_root: self.logical_root,
        }
    }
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
    fn check_budget(&self, now: Time) -> Result<(), String> {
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
        logical_root: u64,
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
            logical_root,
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
            processing_complete: false,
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
    until: Time,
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
    queue_alarm: Option<Time>,
    next_service: Option<Time>,
    retry_at: Option<Time>,
    changed: bool,
    outstanding: BTreeMap<usize, usize>,
}
#[derive(Serialize, Deserialize)]
struct Replica {
    changed: bool,
    actor: usize,
    number: usize,
    busy: usize,
    peak: usize,
    waiting: BTreeMap<u64, Id>,
    pools: Vec<PoolState>,
    open: usize,
    pg_sessions: usize,
    peak_open: usize,
    high: bool,
    worker_alarm: Option<Time>,
    queue_alarm: Option<Time>,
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
    changes: Vec<(usize, Option<Effect>)>,
    expiry: Vec<Timer>,
    ready: Vec<Action>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum End {
    Success,
    Http4xx,
    Http5xx,
    Timeout,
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
            Self::Timeout => "timeout",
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
    detached_ps: u128,
    reasons: BTreeMap<String, u64>,
    submitted: u64,
    timed_attempts: u64,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Kernel {
    pub now: Time,
    changed: Vec<usize>,
    changed_pools: Vec<(usize, usize)>,
    alarms: BTreeSet<(Time, report::Pressure)>,
    maintenance: BTreeSet<(Time, usize, usize)>,
    scans: u64,
    overflow: bool,
    root_failures: Vec<u64>,
    pods: Vec<Replica>,
    bases: Vec<usize>,
    ingress: Vec<Router>,
    effects: Vec<Option<Effect>>,
    jobs: Arena,
    clock: BTreeMap<Time, Frame>,
    immediate: VecDeque<Action>,
    enqueued: u64,
    sessions: usize,
    open_units: u64,

    scheduled: usize,
    scanned_timers: u64,
    reserved: usize,
    requests: u64,
    failed_requests: u64,
    returned: u64,
    work_area: u128,
    lifetime: u128,
    arrivals: Arrivals,
    timer_coverage: report::TimerCoverage,
    stats: Vec<Stat>,
    windows: Windows,
    findings: Findings,
}

impl Kernel {
    fn change(&mut self, p: usize) {
        if !self.pods[p].changed {
            self.pods[p].changed = true;
            self.changed.push(p);
        }
    }
    fn change_pool(&mut self, p: usize, k: usize) {
        if !self.pods[p].pools[k].changed {
            self.pods[p].pools[k].changed = true;
            self.changed_pools.push((p, k));
        }
    }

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
    replay: Option<Time>,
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
    progress: impl Fn(u64) -> Result<(), String>,
) -> Result<Report, String> {
    run(m, s, rules, None, None, None, Some(probe), |k, _| {
        progress(k.now)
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
    let k = if let Some(k) = resume {
        k
    } else {
        let mut pods = vec![];
        let mut bases = vec![];
        let mut maintenance = BTreeSet::new();
        let mut clock: BTreeMap<Time, Frame> = BTreeMap::new();
        for event in &s.events {
            clock
                .entry(event.start_ps)
                .or_default()
                .changes
                .push((event.actor, Some(event.effect)));
            clock
                .entry(event.end_ps)
                .or_default()
                .changes
                .push((event.actor, None));
        }
        for (actor, spec) in m.actors.iter().enumerate() {
            bases.push(pods.len());
            for number in 0..spec.replicas {
                for (k, conn) in spec.connections.iter().enumerate() {
                    let p = conn.pool;
                    if p.min_size > 0 {
                        maintenance.insert((0, pods.len(), k));
                    }
                }
                pods.push(Replica {
                    changed: false,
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
                    pg_sessions: 0,
                    peak_open: 0,
                    high: false,
                    worker_alarm: None,
                    queue_alarm: None,
                });
            }
        }
        Kernel {
            changed: vec![],
            changed_pools: vec![],
            scans: 0,
            overflow: false,
            alarms: BTreeSet::new(),
            root_failures: vec![],
            now: 0,
            pods,
            bases,
            ingress: m.actors.iter().map(|_| Router::default()).collect(),
            effects: vec![None; m.actors.len()],
            jobs: Arena::default(),
            clock,
            immediate: VecDeque::new(),
            scheduled: 0,
            scanned_timers: 0,
            reserved: 0,
            enqueued: 0,
            sessions: 0,
            open_units: 0,
            maintenance,
            requests: 0,
            failed_requests: 0,
            returned: 0,
            work_area: 0,
            lifetime: 0,
            arrivals: Arrivals::new(m, s),
            timer_coverage: report::TimerCoverage::new(s, false),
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
        before(&world.k, world.obs.as_deref_mut())?;
        let initial = world.k.findings.occurrences;
        world.advance()?;
        if world.scan_units() > MAX_SCANS {
            return Err(budget(
                "resource visits",
                world.scan_units(),
                MAX_SCANS,
                world.k.now,
            ));
        }
        let mut request_complete = false;
        if let Some(obs) = &mut world.obs {
            obs.bucket.violations += world.k.findings.occurrences - initial;

            if obs.events.len() > 200_000 {
                return Err("event buffer exceeded 200000 records at one instant".into());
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
            world.finish_observation();
            break;
        }
        if world.k.now + 1 >= s.duration_ps && world.k.jobs.active == 0 {
            if replay.is_some() {
                return Err(format!(
                    "replay time beyond end of scenario at {}ms",
                    milliseconds(world.k.now)
                ));
            }
            world.finish_observation();
            if !world.idle_sessions_reconciled()
                || world.k.returned != world.k.requests
                || world.k.reserved != 0
                || world.k.work_area != world.k.lifetime
                || world.k.pods.iter().any(|r| {
                    r.busy != 0
                        || !r.waiting.is_empty()
                        || r.pools.iter().any(|p| {
                            p.busy != 0 || !p.waiting.is_empty() || !p.outstanding.is_empty()
                        })
                })
            {
                return Err("engine accounting failed after drain".into());
            }
            break;
        }
        let next = world.next_time()?;
        if let Some(obs) = &mut world.obs
            && obs.trace.is_none()
            && next == obs.boundary()
        {
            obs.close_bucket(next);
        }
        world.k.work_area += world.k.jobs.active as u128 * u128::from(next - world.k.now);
        world.k.now = next;
    }
    let report = world.report();
    // Closing a user window can introduce new keys after the last event.
    // Reject them before a recorder publishes the file.
    report.findings.check_limit(0)?;
    Ok(report)
}

impl World<'_> {
    fn branch_key(parent: u64, b: Branch) -> u64 {
        Self::mix(parent ^ branch_salt(b.call.key, b.copy, b.attempt))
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
        if when == Time::MAX {
            self.k.overflow = true;
            return;
        }
        if when == self.k.now {
            self.k.immediate.push_back(action);
            return;
        }
        self.k.scheduled += 1;
        let frame = self.k.clock.entry(when).or_default();
        if frame.ready.is_empty() {
            frame.ready.reserve_exact(1);
        }
        frame.ready.push(action);
    }
    fn timer(&mut self, when: Time, timer: Timer) {
        if when == Time::MAX {
            self.k.overflow = true;
            return;
        }
        debug_assert!(when > self.k.now);
        self.k.scheduled += 1;
        let frame = self.k.clock.entry(when).or_default();
        if frame.expiry.is_empty() {
            frame.expiry.reserve_exact(1);
        }
        frame.expiry.push(timer);
    }
    fn finish_observation(&mut self) {
        if let Some(o) = &mut self.obs {
            o.close_bucket(self.k.now + 1)
        }
    }
    fn scan_units(&self) -> u64 {
        self.k.scans + self.k.open_units + self.k.scanned_timers + self.k.arrivals.scans()
    }
    fn next_time(&self) -> Result<Time, String> {
        let now = self.k.now;
        let mut next = Time::MAX;
        if let Some((&t, _)) = self.k.clock.first_key_value() {
            next = next.min(t)
        }
        if let Some(t) = self.k.arrivals.peek() {
            next = next.min(t)
        }
        if let Some(&(t, _)) = self.k.alarms.first() {
            next = next.min(t)
        }
        if let Some(&(t, _, _)) = self.k.maintenance.first() {
            next = next.min(t)
        }
        if now < self.s.duration_ps - 1 {
            next = next.min(self.s.duration_ps - 1)
        }
        if let Some(end) = self.replay {
            next = next.min(end)
        }
        if let Some(o) = &self.obs
            && o.trace.is_none()
        {
            next = next.min(o.boundary());
            if let Some(period) = o.checkpoint_ps {
                if period == 0 {
                    return Err("zero checkpoint interval".into());
                }
                next = next.min(now.saturating_add(period - now % period));
            }
        }
        if next <= now || next == Time::MAX {
            return Err("event calendar cannot advance virtual time".into());
        }
        Ok(next)
    }
    fn advance(&mut self) -> Result<(), String> {
        let mut frame = self.k.clock.remove(&self.k.now).unwrap_or_default();
        self.k.scheduled -= frame.ready.len() + frame.expiry.len();
        self.k.scans += (frame.ready.len() + frame.expiry.len() + frame.changes.len()) as u64;
        // A release at the exact end of a full second cannot erase that second.
        self.fire_alarms();
        // Install the final capacity in one step, even at adjacent intervals.
        frame
            .changes
            .sort_unstable_by_key(|&(actor, effect)| (actor, effect.is_some()));
        let mut increased = Vec::new();
        let mut changes = frame.changes.into_iter().peekable();
        while let Some((actor, mut effect)) = changes.next() {
            if changes.peek().is_some_and(|(next, _)| *next == actor) {
                effect = changes.next().unwrap().1;
            }
            let start = self.k.bases[actor];
            let old = self.capacity(start);
            self.k.effects[actor] = effect;
            let capacity = self.capacity(start);
            let grant = capacity > old;
            for p in start..start + self.m.actors[actor].replicas {
                self.k.change(p);
                if capacity != old
                    && let Some(o) = &mut self.obs
                {
                    o.bucket.replicas[p]
                        .busy
                        .touch(self.k.now, self.k.pods[p].busy, capacity);
                }
                if grant && !self.k.pods[p].waiting.is_empty() {
                    increased.push(p)
                }
            }
        }
        // Every parent registered its expiry before its children. Process
        // applicable timeouts before a completion or an acquisition grant.
        for action in frame.expiry {
            match action {
                Timer::Expire(id) => self.disconnect(id, End::Timeout),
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
        // Work completion and capacity release take precedence over new
        // arrivals. Ties among new launches or deliveries share a stable
        // rank across deployments, independent of arena slot reuse.
        frame.ready.retain(|a| {
            if let Action::Work(id) = a {
                self.complete(*id);
                false
            } else {
                true
            }
        });
        self.maintain_pools()?;
        for p in increased {
            self.drain_worker(p)?
        }
        self.settle()?;
        if frame.ready.len() > 1 {
            frame.ready.sort_by_key(|a| match *a {
                Action::Launch(b) => self
                    .k
                    .jobs
                    .get(b.parent)
                    .map_or(0, |p| Self::branch_key(p.key, b)),
                Action::Deliver(id) => self.k.jobs.get(id).map_or(0, |r| r.key),
                _ => 0,
            });
        }
        self.k.immediate.extend(frame.ready);
        self.settle()?;
        self.inject()?;
        self.update_resources()?;
        Ok(())
    }
    fn complete(&mut self, id: Id) {
        if let Some(r) = self.k.jobs.get(id) {
            if r.remaining == 0 {
                self.end(id, End::Success)
            } else {
                self.k.jobs.live(id).processing_complete = true
            }
        }
    }
    fn settle(&mut self) -> Result<(), String> {
        while let Some(action) = self.k.immediate.pop_front() {
            self.guard()?;
            match action {
                Action::Wake(i) => self.drain_worker(i)?,
                Action::WakePool(i, k) => self.drain_pool(i, k),
                Action::Launch(branch) => self.launch(branch),
                Action::Deliver(id) => self.deliver(id)?,
                Action::Work(id) => self.complete(id),
            }
        }
        self.guard()
    }
    // A scheduled expiry can outlive its request by minutes. Reclaim
    // only provably stale generations. Preserve the order of every survivor,
    // including multiple expiries due at the same instant.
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
            left > 0 || !frame.changes.is_empty()
        });
        Ok(())
    }
    fn guard(&mut self) -> Result<(), String> {
        if self.k.overflow {
            return Err("scheduled time exceeds the picosecond clock".into());
        }
        if self.session_budget_exceeded() {
            return Err(format!(
                "connection budget exhausted at {}ms ({} sessions, {} routing units). Reduce pool sizes or churn",
                milliseconds(self.k.now),
                self.k.sessions,
                self.k.open_units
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
        while self.k.arrivals.peek() == Some(self.k.now) {
            self.guard()?;
            let Some((i, ordinal)) = self.k.arrivals.pop(self.s)? else {
                continue;
            };
            self.k.requests += 1;
            let w = &self.s.workload[i];
            let key = root_key(self.s.seed, w.key, ordinal);
            let until = match w.timeout_ps {
                Some(t) => Some(
                    self.k
                        .now
                        .checked_add(t)
                        .ok_or("request timeout overflow")?,
                ),
                None => None,
            };
            self.k.timer_coverage.streams[i] = true;
            let id = self.start(w.entry, until, None, logical_root(i, ordinal), key);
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
            self.deliver(id)?;
            self.settle()?;
        }
        Ok(())
    }
    fn start(
        &mut self,
        route: usize,
        deadline: Option<u64>,
        b: Option<Branch>,
        logical_root: u64,
        key: u64,
    ) -> Id {
        let id = self
            .k
            .jobs
            .insert(route, self.k.now, deadline, b, logical_root);
        let request = self.k.jobs.live(id);
        request.key = key;
        request.timing.draw = Self::mix(key ^ 1);
        if let Some(branch) = b {
            let path = key;
            if let Some(fit) = &self.s.timing {
                let parent = self.k.jobs.get(branch.parent).unwrap();
                let rank = parent.timing.inherited.unwrap_or(parent.timing.draw);
                let draw = fit.child_draw(
                    (parent.route, rank),
                    branch.step,
                    branch.copy,
                    Self::mix(path ^ 1),
                    branch.attempt,
                );
                let timing = &mut self.k.jobs.live(id).timing;
                timing.draw = draw;
                timing.inherited = fit.inherited_rank(route, branch.attempt, rank);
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
            o.bucket
                .live
                .touch(self.k.now, self.k.jobs.active as usize, 0);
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
                    self.k.jobs.get(id).unwrap().identity(),
                );
            }
        }
        if let Some(t) = deadline {
            // Capture the actual budget at launch, including forwarded caps.
            // Detached work can lose its deadline before final accounting.
            let stats = &mut self.k.stats[route];
            stats.timed_attempts += 1;
            self.timer(t, Timer::Expire(id))
        }
        id
    }
}

#[cold]
fn budget(resource: &str, count: u64, limit: u64, now: u64) -> String {
    format!(
        "simulation budget exhausted at {}ms: {resource} {count} exceeds {limit}",
        milliseconds(now)
    )
}

fn branch_salt(key: u64, copy: usize, attempt: usize) -> u64 {
    // Attempt zero selects the copy. Real attempts start at one.
    counter_draw(key, ((copy as u64) << 8) | attempt as u64)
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
        jobs.check_budget(10 * MS).unwrap();
        jobs.active += 1;
        assert_eq!(
            jobs.check_budget(11 * MS).unwrap_err(),
            "simulation budget exhausted at 11ms: live operations 10000000 exceeds 9999999"
        );
        jobs.active -= 1;
        jobs.serial += 1;
        assert_eq!(
            jobs.check_budget(12 * MS).unwrap_err(),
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

#[cfg(test)]
mod identity_tests;

#[cfg(test)]
mod execution_tests;
