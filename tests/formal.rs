//! Exhaustive checks of the finite mathematical model and an independent
//! numerical prediction tested against the Rust executable.
#[path = "../formal/pool.rs"]
mod pool;

use pool::{Discipline, Input, Phase::*, Pool, TICKETS};
use std::collections::{HashSet, VecDeque};

// Check the successor using counts, set membership and queue ranks. No replay
// of the imperative permit transfer algorithm.
fn legal(old: &Pool, input: Input, new: &Pool, bound: usize, order: Discipline) -> bool {
    let cap = old.owner.len();
    if new.owner.len() != cap
        || new.waiting.len() > bound
        || (!new.waiting.is_empty() && new.owner.contains(&None))
    {
        return false;
    }
    let mut queue = old.waiting.clone();
    let mut expected = old.phase;
    match input {
        Input::Acquire(i) if old.phase[i] == Fresh => {
            expected[i] = if old.phase.iter().filter(|&&p| p == Holding).count() < cap {
                Holding
            } else if queue.len() == bound {
                Rejected
            } else {
                queue.push(i);
                Waiting
            };
        }
        Input::Acquire(_) => {}
        Input::Tick { expired, completed } => {
            let mut used = 0;
            for (i, phase) in expected.iter_mut().enumerate() {
                let bit = 1 << i;
                match *phase {
                    Holding | Waiting if bit & expired != 0 => *phase = Expired,
                    Holding if bit & completed != 0 => *phase = Returned,
                    Holding => used += 1,
                    _ => {}
                }
            }
            queue.retain(|&i| expired & (1 << i) == 0);
            let n = queue.len();
            for (position, &id) in queue.iter().enumerate() {
                let rank = match order {
                    Discipline::Fifo => position,
                    Discipline::Lifo => n - position - 1,
                };
                if rank < cap - used {
                    expected[id] = Holding;
                }
            }
            queue.retain(|&i| expected[i] == Waiting);
        }
    }
    expected == new.phase
        && queue == new.waiting
        && new.owner.iter().flatten().all(|&id| id < TICKETS)
        && (0..TICKETS).all(|i| {
            let n = new.owner.iter().filter(|&&id| id == Some(i)).count();
            n == usize::from(new.phase[i] == Holding)
                && new.waiting.iter().filter(|&&id| id == i).count()
                    == usize::from(new.phase[i] == Waiting)
        })
}

// Compare the integral of occupancy to completed lifetimes plus open ages.
#[derive(Clone, Copy, Default)]
struct Ledger {
    now: usize,
    area: usize,
    completed: usize,
    start: [Option<usize>; TICKETS],
}

impl Ledger {
    fn advance(mut self, old: &Pool, input: Input, new: &Pool) -> Self {
        if matches!(input, Input::Tick { .. }) {
            self.area += old.owner.iter().flatten().count() + old.waiting.len();
            self.now += 1;
        }
        let mut outstanding = 0;
        for (i, &phase) in new.phase.iter().enumerate() {
            if matches!(phase, Holding | Waiting) {
                outstanding += self.now - *self.start[i].get_or_insert(self.now);
            } else if let Some(start) = self.start[i].take() {
                self.completed += self.now - start;
            }
        }
        assert_eq!(self.area, self.completed + outstanding);
        self
    }
}

#[test]
fn finite_pool_reaches_a_fixed_point() {
    let mut states = 0;
    let mut transitions = 0;
    let masks = 0..1 << TICKETS;
    let actions: Vec<_> = (0..TICKETS)
        .map(Input::Acquire)
        .chain(masks.clone().flat_map(|expired| {
            masks
                .clone()
                .map(move |completed| Input::Tick { expired, completed })
        }))
        .collect();
    for cap in 1..=2 {
        for bound in 0..=2 {
            for order in [Discipline::Fifo, Discipline::Lifo] {
                let empty = Pool::empty(cap);
                let mut fringe = VecDeque::from([(empty.clone(), Ledger::default())]);
                let mut seen = HashSet::from([empty]);
                while let Some((old, history)) = fringe.pop_front() {
                    for &input in &actions {
                        let new = old.step(input, bound, order);
                        assert!(
                            legal(&old, input, &new, bound, order),
                            "{order:?} {bound} {old:?} + {input:?} -> {new:?}"
                        );
                        transitions += 1;
                        let ledger = history.advance(&old, input, &new);
                        if seen.insert(new.clone()) {
                            fringe.push_back((new, ledger));
                        }
                    }
                }
                states += seen.len();
            }
        }
    }
    // Keep the published search bounds in docs/formal/coverage.md reproducible.
    assert_eq!((states, transitions), (1_254, 84_018));
}

#[test]
fn detect_wrong_order_and_late_handoff() {
    let fifo = Discipline::Fifo;
    let pool = (0..3).fold(Pool::empty(1), |p, i| p.step(Input::Acquire(i), 2, fifo));
    let release = Input::Tick {
        expired: 0,
        completed: 1,
    };
    let lifo = pool.step(release, 2, Discipline::Lifo);
    assert!(!legal(&pool, release, &lifo, 2, fifo));
    let race = Input::Tick {
        expired: 2,
        completed: 1,
    };
    let late = pool.step(release, 2, fifo);
    assert!(!legal(&pool, race, &late, 2, fifo));
    let on_time = pool.step(race, 2, fifo);
    assert_eq!(on_time.phase, [Returned, Expired, Holding]);
    assert!(legal(&pool, race, &on_time, 2, fifo));
}

mod support;
use support::invoke;

const EMPTY: &str = "invariants: []";

fn frame(scene: &str, traffic: &str, at: u64) -> serde_json::Value {
    invoke(
        scene,
        traffic,
        EMPTY,
        &["replay", "--scenario", "case", "--at", &format!("{at}ms")],
        0,
    )
}

#[test]
fn queue_order_changes_the_tail_while_preserving_the_occupancy_integral() {
    let traffic = "scenarios:
  - name: case
    duration: 20ms
    workload: [{id: w0001, journey: api.get, rps: 500}]";

    // Arrivals 0,2,...,18. Departures 5,10,...,50. Occupancy area
    // = sum(departures) - sum(arrivals) = 275 - 90 = 185 request-ms.
    // FIFO serves the last arrival last. LIFO serves the second one last.
    for (discipline, p99, second_start) in [("fifo", 50 - 18, 2), ("lifo", 50 - 2, 4)] {
        let scene = format!(
            "actors:
  - id: api
    name: api
    workers: 1
    queue: {{capacity: 10, discipline: {discipline}}}
    routes:
      - {{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 5, p100: 5}}}}"
        );
        let done = invoke(&scene, traffic, EMPTY, &["run"], 0);
        assert_eq!(done["operation_ms"], 185);
        assert_eq!(done["occupancy_ms"], 185);
        assert_eq!(done["routes"]["api.get"]["p99_ms"], p99);

        // By 11ms there have been six arrivals and two departures.
        // Occupancy = 5+10+4*11 - (0+2+4+6+8+10) = 29 request-ms.
        let frame = frame(&scene, traffic, 11);
        let completed = 5 + (10 - second_start);
        let live = frame["snapshot"]["requests"].as_array().unwrap();
        let ages: u64 = live.iter().map(|r| r["elapsed_ms"].as_u64().unwrap()).sum();
        assert_eq!(live.len(), 4);
        assert_eq!(frame["operation_ms"], completed);
        assert_eq!(frame["occupancy_ms"], 29);
        assert_eq!(completed + ages, 29);
    }
}

#[test]
fn failed_handoff_cannot_reacquire_for_a_cancelled_sibling() {
    let scene = "actors:
  - id: a
    name: a
    workers: 4
    routes:
      - {id: one, endpoint_name: one, protocol: http1, latency_ms: {p0: 5, p100: 5}}
      - {id: two, endpoint_name: two, protocol: http1, latency_ms: {p0: 10, p100: 10}}
    connections:
      - {target: b, protocol: http1, network_ms: 2, timeout_ms: 50, pool: {size: 1, queue_capacity: 5}}
      - {target: gate, protocol: http1, timeout_ms: 5, pool: {size: 4}}
  - id: gate
    name: gate
    workers: 4
    routes: [{id: check, endpoint_name: check, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
  - id: b
    name: b
    workers: 4
    routes:
      - {id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 3, p100: 3}}";
    // At 2ms the first call reaches B as the second caller's 1ms
    // prerequisite completes. If B is down, the queued call fails
    // during handoff. Its sibling must never receive a permit.
    for (event, failed) in [
        ("[]", 0),
        (
            "[{at: 2ms, duration: 2ms, target: b, unavailable_replicas: 1}]",
            1,
        ),
    ] {
        let traffic = format!(
            "scenarios:
  - name: race
    duration: 5ms
    workload:
      - {{id: w0001, journey: a.one, rps: 1000, duration: 1ms}}
      - {{id: w0002, journey: a.two, rps: 1000, start: 1ms, duration: 1ms}}
    journeys:
      - {{entry: a.one, calls: [{{id: c0001, target: b.get}}]}}
      - entry: a.two
        calls:
          - {{id: c0001, target: b.get}}
          - {{target: gate.check, id: checked}}
          - {{id: c0003, target: b.get, after: [checked]}}
    events: {event}"
        );
        // The single lease reaches 100% utilization in both cases.
        let report = invoke(scene, &traffic, EMPTY, &["run"], 1);
        let routes = &report["routes"];
        assert_eq!(routes["a.one"]["failures"], failed);
        assert_eq!(routes["a.two"]["failures"], failed);
        assert_eq!(routes["gate.check"]["attempts"], 1);
        assert_eq!(routes["b.get"]["attempts"], routes["b.get"]["completed"]);
        if failed == 1 {
            assert_eq!(routes["b.get"]["reasons"]["unavailable"], 2);
        } else {
            assert_eq!(routes["b.get"]["attempts"], 3);
            assert_eq!(routes["b.get"]["failures"], 0);
        }
    }
}

const ONE_READ: &str = "scenarios:
  - name: case
    duration: 8ms
    workload: [{id: w0001, journey: api.get, rps: 1000, duration: 1ms}]
    journeys: [{entry: api.get, calls: [{id: c0001, target: db.read}]}]";

fn database(connection: &str, pool: &str, operation: &str, latency: u64) -> String {
    format!(
        "actors:
  - id: api
    name: api
    workers: 4
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: {latency}, p100: {latency}}}}}]
    connections:
      - target: db
        protocol: postgres_simple
        pool: {{size: 4{pool}}}
        {connection}
  - id: db
    name: db
    workers: 4
    max_connections: 20
    operations: [{{id: read, operation_name: read, protocol: postgres_simple, {operation}}}]"
    )
}

#[test]
fn physical_occupancy_outlives_the_callers_single_timeout() {
    // At t=2 the caller expires. The query would complete at 5. The
    // worker and lease stay together until release, even across a tie.
    for delay in [0, 1, 3, 6] {
        for policy in ["cancel", "continue"] {
            for forwarded in [false, true] {
                let scene = database(
                    &format!(
                        "timeout_ms: 2\n        cancel_ms: {delay}\n        propagate_deadline: {forwarded}"
                    ),
                    "",
                    &format!("latency_ms: {{p0: 5, p100: 5}}, on_disconnect: {policy}"),
                    5,
                );
                let release = match (forwarded, policy) {
                    (true, _) => 2,
                    (false, "continue") => 5,
                    _ => (2 + delay).min(5),
                };
                let report = invoke(&scene, ONE_READ, EMPTY, &["run"], 1);
                let read = &report["routes"]["db.read"];
                assert_eq!(read["completed"], 1);
                assert_eq!(read["reasons"]["timeout"], 1);
                assert_eq!(read["detached_ms"], release - 2, "{scene}");
                assert_eq!(report["operation_ms"], 2 + release);
                assert_eq!(report["occupancy_ms"], 2 + release);
                let snap = frame(&scene, ONE_READ, 2);
                let actors = &snap["snapshot"]["actors"];
                let held = usize::from(release > 2);
                assert_eq!(actors["db-0"]["busy"], held, "{scene}");
                assert_eq!(actors["api-0"]["pools"]["db"]["busy"], held);
                assert_eq!(snap["routes"]["db.read"]["completed"], 1);
            }
        }
    }
}

#[test]
fn two_sessions_retire_at_the_busy_and_idle_boundaries() {
    // Opens at 0ms and 0.5ms return at 3ms and 3.5ms. A lifetime
    // expiry during a lease cannot preempt work. If both retire, the
    // 1ms refill follows the second return.
    let traffic = ONE_READ.replace("rps: 1000", "rps: 2000");
    for lifetime in [2, 3, 7] {
        for eviction in ["all", "excess"] {
            let scene = database(
                "timeout_ms: 10",
                &format!(
                    ", min_size: 1, max_lifetime_ms: {lifetime}, idle_timeout_ms: 1, idle_eviction: {eviction}"
                ),
                "latency_ms: {p0: 3, p100: 3}",
                3,
            );
            let returned = lifetime <= 3;
            for (at, in_use, idle, retired) in [
                (2, 2, 0, 0),
                (3, 1, if returned { 0 } else { 1 }, usize::from(returned)),
                (4, 0, usize::from(!returned), if returned { 2 } else { 1 }),
                (5, 0, 1, if returned || eviction == "all" { 2 } else { 1 }),
            ] {
                let sample = frame(&scene, &traffic, at);
                let actors = &sample["snapshot"]["actors"];
                let pool = &actors["api-0"]["pools"]["db"];
                assert_eq!(pool["busy"], in_use);
                assert_eq!(pool["idle"], idle, "at {at}ms for {scene}");
                assert_eq!(pool["retired"], retired);
                assert_eq!(actors["db-0"]["open"], in_use + idle);
            }
        }
    }
}

#[test]
fn dependency_time_is_the_longest_successful_prerequisite_path() {
    // Two 2ms lookups share a single worker. On a 3ms deadline the
    // second times out in flight. Its retry succeeds at 5, if allowed.
    for (timeout, attempts, lookup_end) in [(6, 1, Some(4)), (3, 2, Some(5)), (3, 1, None)] {
        for other in [1, 4, 7] {
            for finish in [1, 3] {
                let latency = other.max(4) + finish;
                let scene = format!("actors:
  - id: api
    name: api
    workers: 1
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: {latency}, p100: {latency}}}}}]
    connections:
      - {{target: b, protocol: http1, timeout_ms: {timeout}, retry: {{max_attempts: {attempts}}}, pool: {{size: 5}}}}
      - {{target: c, protocol: http1, timeout_ms: 10, pool: {{size: 5}}}}
  - id: b
    name: b
    workers: 1
    queue: {{capacity: 1}}
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 2, p100: 2}}}}]
  - id: c
    name: c
    workers: 3
    routes:
      - {{id: other, endpoint_name: other, protocol: http1, latency_ms: {{p0: {other}, p100: {other}}}}}
      - {{id: finish, endpoint_name: finish, protocol: http1, latency_ms: {{p0: {finish}, p100: {finish}}}}}");
                let traffic = "scenarios:
  - name: case
    duration: 1ms
    workload: [{id: w0001, journey: api.get, rps: 1000}]
    journeys:
      - entry: api.get
        calls:
          - {id: c0001, target: c.finish, after: [lookup, peer]}
          - {target: b.get, id: lookup, count: 2}
          - {target: c.other, id: peer}";
                let report = invoke(
                    &scene,
                    traffic,
                    EMPTY,
                    &["run"],
                    if timeout == 3 { 1 } else { 3 },
                );
                let routes = &report["routes"];
                assert_eq!(
                    routes["c.finish"]["attempts"],
                    usize::from(lookup_end.is_some())
                );
                if let Some(lookup) = lookup_end {
                    let end = lookup.max(other) + finish;
                    assert_eq!(routes["api.get"]["p99_ms"], end, "{traffic}");
                    assert_eq!(report["failed_requests"], 0);
                } else {
                    assert_eq!(report["failed_requests"], 1);
                }
            }
        }
    }
}

#[test]
fn disconnect_delivery_at_a_prerequisite_reply_controls_the_next_lease() {
    // The caller times out at 2; lookup finishes at 3. If cancellation
    // wins the tie, the dependent write never starts. Otherwise the old
    // database session retires on return and the write needs another one.
    let traffic = "scenarios:
  - name: case
    duration: 7ms
    workload: [{id: w0001, journey: api.get, rps: 1000, duration: 1ms}]
    journeys:
      - {entry: api.get, calls: [{id: c0001, target: worker.run}]}
      - entry: worker.run
        calls:
          - {target: db.lookup, id: lookup}
          - {id: c0002, target: db.write, after: [lookup]}";
    for (policy, finish, writes) in [("cancel", 3, 0), ("continue", 6, 1)] {
        let scene = format!("actors:
  - id: api
    name: api
    workers: 4
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 6, p100: 6}}}}]
    connections:
      - {{target: worker, protocol: http1, timeout_ms: 2, cancel_ms: 1, pool: {{size: 4}}}}
  - id: worker
    name: worker
    workers: 4
    routes: [{{id: run, endpoint_name: run, protocol: http1, latency_ms: {{p0: 6, p100: 6}}, on_disconnect: {policy}}}]
    connections:
      - {{target: db, protocol: postgres_simple, timeout_ms: 12, pool: {{size: 4, min_size: 1, max_lifetime_ms: 2}}}}
  - id: db
    name: db
    workers: 4
    max_connections: 20
    operations:
      - {{id: lookup, operation_name: lookup, protocol: postgres_simple, latency_ms: {{p0: 3, p100: 3}}}}
      - {{id: write, operation_name: write, protocol: postgres_simple, latency_ms: {{p0: 3, p100: 3}}}}");
        let done = invoke(&scene, traffic, EMPTY, &["run"], 1);
        assert_eq!(done["routes"]["db.write"]["attempts"], writes);
        assert_eq!(done["routes"]["worker.run"]["reasons"]["timeout"], 1);
        assert_eq!(done["routes"]["worker.run"]["detached_ms"], finish - 2);
        assert_eq!(done["operation_ms"], 2 + finish + 3 + 3 * writes);
        let snap = frame(&scene, traffic, 3);
        let actors = &snap["snapshot"]["actors"];
        assert_eq!(actors["worker-0"]["pools"]["db"]["busy"], writes);
        assert_eq!(actors["worker-0"]["pools"]["db"]["retired"], writes);
        assert_eq!(actors["api-0"]["pools"]["worker"]["busy"], 0);
        assert_eq!(actors["db-0"]["open"], writes);
    }
}
