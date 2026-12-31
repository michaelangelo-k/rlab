//! Exercise the general executor directly, independently of study selection.
use super::*;

fn run_at(m: &Model, at: Option<u64>) -> Report {
    let rules = Rules::parse(m, "invariants: []").unwrap();
    execute(m, &m.scenarios[0], &rules, at, None, None, |_, _| Ok(())).unwrap()
}

fn one_server(duration: &str, workers: usize, queue: usize, rps: u64, interval: &str) -> Model {
    let actors = format!("actors:
  - id: service
    name: api
    workers: {workers}
    queue: {{capacity: {queue}}}
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: {duration}, p100: {duration}}}}}]");
    let conditions = format!(
        "scenarios:
  - name: load
    duration: {interval}
    workload: [{{id: source, journey: api.get, rps: {rps}}}]"
    );
    parse(&actors, &conditions).unwrap()
}

#[test]
fn two_arrivals_in_one_millisecond_can_be_distinguished() {
    // At 2500/s starts are 400 us apart. At 1250/s they are 800 us apart.
    // The second arrival at exactly the first completion can take the worker.
    for (rps, interval, latency, failures) in [
        (2500, "0.8ms", "0.3", 0),
        (2500, "0.8ms", "0.4", 0),
        (2500, "0.8ms", "0.400000001", 1),
        (2500, "0.8ms", "0.6", 1),
        (1250, "1.6ms", "0.6", 0),
    ] {
        let mut m = one_server(latency, 1, 0, rps, interval);
        m.scenarios[0].compare = true;
        let r = run_at(&m, None);
        assert_eq!((r.requests, r.failed_requests), (2, failures));
        assert_eq!(
            r.root_failures,
            if failures == 1 { vec![1] } else { vec![] }
        );
    }
}

#[test]
fn an_exact_timeout_beats_a_reply_but_a_picosecond_earlier_succeeds() {
    for (ms, failures) in [("0.999999999", 0), ("1", 1), ("1.000000001", 1)] {
        let mut m = one_server(ms, 1, 0, 1000, "5ms");
        m.scenarios[0].workload[0].timeout_ps = Some(MS);
        let r = run_at(&m, None);
        assert_eq!(r.failed_requests, 5 * failures);
        assert_eq!(r.routes["api.get"].completed, 5);
        assert_eq!(r.operation_ps, r.occupancy_ps);
        assert_eq!(r.operation_ps, 5 * u128::from(MS - 1 + failures));
    }
}

#[test]
fn finite_worker_queue_matches_independent_finish_time_recurrence() {
    // FCFS with deterministic service. At each arrival discard jobs already
    // finished. The first job ahead that frees a worker gives the start time.
    for servers in 1..=3 {
        for queue in 0..=3 {
            for service in [0, 125, 250, 375, 750, 999, 1777] {
                let ms = format!("{}.{:03}", service / 1000, service % 1000);
                let m = one_server(&ms, servers, queue, 4000, "10ms");
                let mut due = VecDeque::new();
                let mut drops = 0;
                let mut area = 0u128;
                for i in 0..40 {
                    let at = i * 250;
                    while due.front().is_some_and(|&t| t <= at) {
                        due.pop_front();
                    }
                    if due.len() >= servers + queue {
                        drops += 1;
                        continue;
                    }
                    let start = if due.len() < servers {
                        at
                    } else {
                        due[due.len() - servers]
                    };
                    let end = start + service;
                    area += (end - at) as u128 * u128::from(MS / 1000);
                    due.push_back(end);
                }
                let r = run_at(&m, None);
                assert_eq!(
                    (
                        r.requests,
                        r.failed_requests,
                        r.operation_ps,
                        r.occupancy_ps
                    ),
                    (40, drops, area, area)
                );
            }
        }
    }
}

#[test]
fn sustained_pressure_triggers_on_the_exact_release_boundary() {
    for (ms, fires) in [
        ("999.999999999", false),
        ("1000", true),
        ("1000.000000001", true),
    ] {
        let m = one_server(ms, 1, 0, 1, "1ms");
        let r = run_at(&m, None);
        let when = r
            .findings
            .violations
            .get("worker_utilization api-0")
            .and_then(|f| f.first_ps);
        assert_eq!(when, fires.then_some(SECOND));
    }
}

const ACTORS:&str = "
actors:
  - id: caller
    name: caller
    replicas: 2
    workers: 4
    routes: [{id: submit, endpoint_name: submit, protocol: http1, latency_ms: {p0: 3, p100: 3}}]
    connections:
      - target: target
        protocol: http1
        balance: least_outstanding_requests
        timeout_ms: 5
        network_ms: 1
        pool: {size: 16}
      - target: target
        protocol: postgres_simple
        timeout_ms: 5
        pool: {size: 4}
  - id: target
    name: target
    replicas: 3
    workers: 16
    max_connections: 2
    routes: [{id: fetch, endpoint_name: fetch, protocol: http1, latency_ms: {p0: 2, p100: 2}, on_disconnect: continue}]
    operations: [{id: query, operation_name: query, protocol: postgres_simple, latency_ms: {p0: 2, p100: 2}, on_disconnect: continue}]";
const LOAD: &str = "
scenarios:
  - name: demo
    duration: 12ms
    workload: [{id: client, journey: caller.submit, rps: 1000, duration: 1ms}]
    journeys:
      - entry: caller.submit
        calls: [{id: read, target: target.fetch}]";

fn state(m: &Model, at: u64) -> serde_json::Value {
    serde_json::to_value(run_at(m, Some(at)).snapshot.unwrap()).unwrap()["actors"].take()
}

#[test]
fn dispatch_reserves_immediately_even_on_reuse_without_reading_server_workers() {
    // Two clients use three addresses each. None of the fifteen HTTP requests
    // has reached the server at the observation point. Both have a PostgreSQL
    // operation occupying a server worker on replica 0, outside HTTP's pool.
    let load = LOAD
        .replace("rps: 1000", "rps: 2000")
        .replace(
            "target.fetch}",
            "target.fetch, count: 15}, {id: db, target: target.query}",
        )
        .replace(
            "1ms}]",
            "1ms}, {id: later, journey: caller.submit, rps: 2000, start: 5ms, duration: 1ms}]",
        );
    let m = parse(ACTORS, &load).unwrap();
    for at in [MS / 2, 5 * MS + MS / 2] {
        let actors = state(&m, at);
        for i in 0..2 {
            let client = &actors[format!("caller-{i}")]["pools"];
            let http = &client["target#http1"];
            assert_eq!(http["busy"], 15);
            assert_eq!(
                http["outstanding_by_replica"],
                serde_json::json!({"target-0":5,"target-1":5,"target-2":5})
            );
            assert_eq!(client["target#postgres_simple"]["busy"], 1);
        }
        assert_eq!(actors["target-0"]["postgres_sessions"], 2);
        assert_eq!(actors["target-0"]["open"], 12);
        assert_eq!(actors["target-0"]["busy"], 2);
        assert_eq!(actors["target-1"]["busy"], 0);
        assert_eq!(actors["target-2"]["busy"], 0);
    }
    assert_eq!(run_at(&m, None).failed_requests, 0);
}

#[test]
fn abandoned_http_frees_the_lease_while_postgres_drains() {
    let load = LOAD.replace(
        "    journeys:",
        "    events: [{target: target, at: 0ms, duration: 2ms, extra_ms: 8}]\n    journeys:",
    );
    for (operation, client, postgres) in [
        ("fetch", "target#http1", false),
        ("query", "target#postgres_simple", true),
    ] {
        let scene = ACTORS
            .replace(
                "timeout_ms: 5",
                "timeout_ms: 5\n        retry: {max_attempts: 2}",
            )
            .replace("size: 16", "size: 1")
            .replace("size: 4", "size: 1");
        let m = parse(
            &scene,
            &load.replace("target.fetch", &format!("target.{operation}")),
        )
        .unwrap();
        let actors = state(&m, 5 * MS);
        let p = &actors["caller-0"]["pools"][client];
        let counts = p["outstanding_by_replica"].as_object().unwrap();
        assert_eq!(counts.len(), usize::from(!postgres));
        assert_eq!(p["busy"], 1);
        let r = run_at(&m, None);
        assert_eq!(r.failed_requests, u64::from(postgres));
        let route = &r.routes[&format!("target.{operation}")];
        assert_eq!(route.detached, 1);
        assert_eq!(route.attempts, 2);
        assert_eq!(route.reasons.contains_key("pool_full"), postgres);
        assert_eq!(
            route.detached_ps,
            u128::from(MS) * if postgres { 5 } else { 6 }
        );
    }
}

#[test]
fn checkpoints_at_arbitrary_times_preserve_reports_and_time_integrals() {
    let m = parse(ACTORS, &LOAD.replace("1ms}]", "5ms}]")).unwrap();
    let rules = Rules::parse(&m, "invariants: []").unwrap();
    let expected = run_at(&m, None);
    for width in [MS / 3, MS, 17 * MS] {
        let mut obs = Observer::new(&m, 0, width, true, true).unwrap();
        let mut live = crate::observation::Gauge::default();
        obs.checkpoint_ps = Some(7 * MS / 8);
        let mut state = None;
        let recorded = execute(
            &m,
            &m.scenarios[0],
            &rules,
            None,
            None,
            Some(&mut obs),
            |k, o| {
                let o = o.unwrap();
                if k.now == 7 * MS / 8 {
                    state = Some(serde_json::to_vec(k).unwrap());
                }
                if k.now - o.bucket.start >= width {
                    live.join(&o.rotate(&m).live);
                }
                Ok(())
            },
        )
        .unwrap();
        live.join(&obs.bucket.live);
        assert_eq!(live.duration_ps, 12 * MS);
        assert_eq!(live.sum, expected.operation_ps);
        assert_eq!(live.max, 6);
        assert_eq!(recorded.scans, expected.scans);
        assert_eq!(
            serde_json::to_value(recorded).unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
        for at in [7 * MS / 8, MS - 1, MS, MS + 1, 3 * MS, 10 * MS + 1] {
            let k = serde_json::from_slice(state.as_ref().unwrap()).unwrap();
            let from_checkpoint = execute(
                &m,
                &m.scenarios[0],
                &rules,
                Some(at),
                Some(k),
                None,
                |_, _| Ok(()),
            )
            .unwrap();
            assert_eq!(
                serde_json::to_value(from_checkpoint).unwrap(),
                serde_json::to_value(run_at(&m, Some(at))).unwrap()
            );
        }
    }
}

#[test]
fn active_timer_work_depends_on_changes_not_elapsed_picoseconds() {
    // At 24 hours a fixed-step loop would visit 86.4 million milliseconds.
    // The only outstanding timer is a service completion after 1 ms.
    let mut m = one_server("1", 1, 0, 1000, "1ms");
    m.scenarios[0].duration_ps = DAY;
    let rules = Rules::parse(&m, "invariants: []").unwrap();
    let mut visited = vec![];
    let r = execute(&m, &m.scenarios[0], &rules, None, None, None, |k, _| {
        visited.push(k.now);
        Ok(())
    })
    .unwrap();
    assert_eq!(visited, [0, MS, DAY - 1]);
    assert_eq!(r.operation_ps, u128::from(MS));
    assert_eq!(r.scans, 4); // rate, admission, timer, release
}

#[test]
fn one_clients_endpoint_view_is_independent_of_other_clients() {
    let pick = |pool: &mut PoolState| {
        pool.select(
            Balance::LeastOutstandingRequests,
            10,
            10..13,
            true,
            123,
            &mut 0,
        )
        .unwrap()
    };
    let mut a = PoolState::default();
    let mut b = PoolState::default();
    let initial = pick(&mut a);
    a.dispatched(initial);
    assert_ne!(pick(&mut a), initial);
    assert_eq!(pick(&mut b), initial);
    a.returned(initial);
    assert_eq!(pick(&mut a), initial);
}

#[test]
fn delayed_cancellation_never_closes_a_replacement_query() {
    let scene = ACTORS
        .replace("on_disconnect: continue", "on_disconnect: cancel")
        .replace(
            "timeout_ms: 5",
            "timeout_ms: 5\n        cancel_ms: 3\n        retry: {max_attempts: 2}",
        );
    let load = LOAD.replace("target.fetch", "target.query").replace(
        "    journeys:",
        "    events: [{target: target, at: 0ms, duration: 1ms, extra_ms: 4}]\n    journeys:",
    );
    // At 5 the client abandons the original. The late result drains its
    // session at 6. The retry completes at 7. Cancellation at 8 is stale.
    let m = parse(&scene, &load).unwrap();
    let actors = state(&m, 5 * MS);
    let pool = &actors["caller-0"]["pools"]["target#postgres_simple"];
    assert_eq!(pool["busy"], 2);
    assert_eq!(
        pool["outstanding_by_replica"],
        serde_json::json!({"target-1":1})
    );
    let r = run_at(&m, None);
    assert_eq!(r.routes["target.query"].detached_ps, u128::from(MS));
    assert_eq!(r.routes["target.query"].completed, 2);
    assert_eq!(r.routes["caller.submit"].p99_ps, Some(7 * MS));
    assert_eq!(r.failed_requests, 0);
}

#[test]
fn sampling_and_checkpoint_frequency_cannot_trigger_pool_refill() {
    let scene = ACTORS.replace("size: 16", "size: 16, min_size: 1");
    let load=LOAD.replace("    journeys:","    events: [{target: target, at: 0ms, duration: 2.25ms, unavailable_replicas: 3}]\n    journeys:");
    let m = parse(&scene, &load).unwrap();
    let rules = Rules::parse(&m, "invariants: []").unwrap();
    for at in [2 * MS + MS / 2, 3 * MS] {
        let expected = state(&m, at);
        let mut obs = Observer::new(&m, 0, 10 * MS, false, false).unwrap();
        obs.checkpoint_ps = Some(MS / 100);
        let observed = execute(
            &m,
            &m.scenarios[0],
            &rules,
            Some(at),
            None,
            Some(&mut obs),
            |_, _| Ok(()),
        )
        .unwrap();
        let actual = serde_json::to_value(observed.snapshot.unwrap()).unwrap()["actors"].take();
        assert_eq!(actual, expected);
        let p = &actual["caller-1"]["pools"]["target#http1"];
        assert_eq!(p["warm_failures"], 3);
        assert_eq!(p["idle"], usize::from(at == 3 * MS));
    }
}

fn capture(m: &Model) -> (Report, Observer) {
    let rules = Rules::parse(m, "invariants: []").unwrap();
    let mut observer = Observer::new(m, 0, m.scenarios[0].duration_ps, false, false).unwrap();
    let report = execute(
        m,
        &m.scenarios[0],
        &rules,
        None,
        None,
        Some(&mut observer),
        |_, _| Ok(()),
    )
    .unwrap();
    (report, observer)
}

#[test]
fn zero_duration_admissions_count_as_peaks_without_occupancy() {
    let (r, o) = capture(&one_server("0", 1, 0, 1000, "10ms"));
    assert_eq!(
        (r.requests, r.peak_live_operations, r.operation_ps),
        (10, 1, 0)
    );
    let replica = &o.bucket.replicas[0];
    assert_eq!(replica.admitted, 10);
    for gauge in [&o.bucket.live, &replica.busy] {
        assert_eq!(gauge.transition_peak, Some(1));
        assert_eq!((gauge.sum, gauge.max, gauge.at_capacity_ps), (0, 0, 0));
    }
    assert_eq!(replica.busy.first_touch_ps, Some(0));
    assert_eq!(replica.busy.first_at_capacity_ps, None);
}

#[test]
fn simultaneous_zero_duration_siblings_can_touch_an_entire_queue() {
    let load = LOAD.replace("target.fetch}", "target.fetch, count: 2}");
    let actors = ACTORS
        .replace("network_ms: 1", "network_ms: 0")
        .replace("replicas: 3", "replicas: 1")
        .replace("p0: 2, p100: 2", "p0: 0, p100: 0")
        .replace("workers: 16", "workers: 1\n    queue: {capacity: 1}");
    for pool in [true, false] {
        let scene = if pool {
            actors.replace(
                "size: 16",
                "size: 1, queue_capacity: 1, acquire_timeout_ms: 1",
            )
        } else {
            actors.clone()
        };
        let m = parse(&scene, &load).unwrap();
        let (r, o) = capture(&m);
        assert_eq!((r.operations, r.failed_requests), (3, 0));
        let queue = if pool {
            &o.bucket.replicas[0].pools[0].waiting
        } else {
            &o.bucket.replicas[2].queued
        };
        assert_eq!(queue.transition_peak, Some(1));
        assert_eq!(queue.first_touch_ps, Some(0));
        assert_eq!((queue.max, queue.sum), (0, 0));
    }
}

#[test]
fn sparse_rate_windows_are_charged_and_interruptible_without_arrivals() {
    let load = LOAD.replace("12ms", "10ms").replace(
        "rps: 1000, duration: 1ms",
        "rps: {window: 1ns, points: [{percentile: p50, value: 0}, {percentile: p100, value: 1}]}",
    );
    let m = parse(ACTORS, &load).unwrap();
    let rules = Rules::parse(&m, "invariants: []").unwrap();
    let mut s = m.scenarios[0].clone();
    s.pattern = crate::traffic::Pattern::Random;
    let interrupted = execute(&m, &s, &rules, None, None, None, |k, _| {
        if k.now > 0 && k.now < MS {
            Err("stopped".into())
        } else {
            Ok(())
        }
    });
    assert_eq!(interrupted.err().as_deref(), Some("stopped"));
    s.duration_ps = MS / 100;
    s.workload[0].end_ps = s.duration_ps;
    let report = execute(&m, &s, &rules, None, None, None, |_, _| Ok(())).unwrap();
    assert_eq!((report.requests, report.scans), (0, 10_000));
}
