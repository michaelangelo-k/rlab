//! Exercise the real CLI and independently derived boundaries on small scenes.
use serde_json::Value;
use std::fs;

mod support;
use support::invoke;

const EMPTY: &str = "invariants: []";
const PAIR: &str = "
actors:
  - id: a
    name: a
    workers: 16
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}]
    connections:
      - target: b
        protocol: http1
        timeout_ms: 10
        pool: {size: 8}
  - id: b
    name: b
    workers: 8
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}]";
fn one(calls: &str) -> String {
    format!(
        "scenarios:
  - name: demo
    duration: 1ms
    workload: [{{id: w0001, journey: a.get, rps: 1000}}]
    journeys:
      - {{entry: a.get, calls: [{calls}]}}"
    )
}

#[test]
fn prerequisite_consumes_the_budget_before_the_next_call_can_start() {
    // Each call can use 5ms. A 10ms client budget fits the pair. One
    // millisecond less is already a configuration conflict.
    let scene = PAIR
        .replacen("p0: 2, p100: 2", "p0: 4, p100: 4", 1)
        .replace(
            "timeout_ms: 10",
            "timeout_ms: 5\n        propagate_deadline: true",
        );
    let calls = one("{target: b.get, id: first}, {id: c0002, target: b.get, after: [first]}");
    for (deadline, code) in [(10, 0), (9, 1)] {
        let work = calls.replace("rps: 1000", &format!("rps: 1000, timeout_ms: {deadline}"));
        let r = invoke(&scene, &work, EMPTY, &["run", "--validate-only"], code);
        assert_eq!(r["configuration"]["occurrences"], code);
        if code == 1 {
            let why = &r["configuration"]["violations"]["retry_budget_fits_deadline client -> a.get -> b.get"]
                ["evidence"];
            assert!(
                why.as_str()
                    .unwrap()
                    .contains("5ms for prerequisites + 1 x 5ms + 0ms backoff = 10ms.")
            );
        }
    }

    // At 2ms the first reply ties the client deadline. At 3ms the
    // reply releases the dependent call just before cancellation.
    for (deadline, attempts) in [(2, 1), (3, 2)] {
        let work = calls.replace("rps: 1000", &format!("rps: 1000, timeout_ms: {deadline}"));
        let run = invoke(&scene, &work, EMPTY, &["run"], 1);
        assert_eq!(run["routes"]["b.get"]["attempts"], attempts);
        assert_eq!(run["failed_requests"], 1);
    }
}

#[test]
fn expires_before_simultaneous_reply_and_ignores_stale_timers() {
    for (timeout, code) in [(2, 1), (3, 0)] {
        // Isolate expiry from pool exhaustion on clustered arrivals.
        let scene = PAIR
            .replace("timeout_ms: 10", &format!("timeout_ms: {timeout}"))
            .replace("size: 8", "size: 64")
            .replace("workers: 8", "workers: 64");
        let work = one("{id: c0001, target: b.get}").replace("1ms", "100ms");
        let r = invoke(&scene, &work, EMPTY, &["run"], code);
        assert_eq!(r["routes"]["b.get"]["failures"], code * 100);
        assert_eq!(r["routes"]["a.get"]["completed"], 100);
        assert_eq!(r["occupancy_ms"], 400);
    }
}

#[test]
fn acquisition_deadline_removes_only_the_expired_waiter() {
    for (timeout, ok) in [(2, false), (3, true)] {
        // The single lease serves the two 2ms calls sequentially.
        let scene = PAIR
            .replacen("p0: 2, p100: 2", "p0: 4, p100: 4", 1)
            .replace(
                "size: 8",
                &format!("size: 1, queue_capacity: 1, acquire_timeout_ms: {timeout}"),
            );
        let r = invoke(
            &scene,
            &one("{id: c0001, target: b.get}, {id: c0002, target: b.get}"),
            EMPTY,
            &["run"],
            1,
        );
        assert_eq!(r["routes"]["a.get"]["failures"], u64::from(!ok));
        if ok {
            assert_eq!(r["routes"]["a.get"]["p99_ms"], 4)
        } else {
            assert_eq!(r["routes"]["b.get"]["reasons"]["acquire_timeout"], 1)
        }
    }
}

#[test]
fn cancellation_removes_queued_siblings_and_returns_every_lease() {
    let scene = PAIR
        .replacen("p0: 2, p100: 2", "p0: 8, p100: 8", 1)
        .replace("size: 8", "size: 1, queue_capacity: 4");
    let work = one("{id: c0001, target: b.get, count: 4}")
        .replace("rps: 1000", "rps: 1000, timeout_ms: 1");
    let r = invoke(&scene, &work, EMPTY, &["run"], 1);
    assert_eq!(r["routes"]["b.get"]["reasons"]["cancelled"], 4);
    assert_eq!(r["operation_ms"], 5);
}

#[test]
fn dns_remembers_an_empty_answer_until_exact_expiry() {
    let traffic = one("{id: c0001, target: b.get}").replace("1ms", "6ms")
        + "\n    events: [{target: b, at: 0ms, duration: 2ms, unavailable_replicas: 1}]";
    for (ttl, failed) in [(0, 2), (4, 4)] {
        let scene = PAIR.replace(
            "timeout_ms: 10",
            &format!("timeout_ms: 10\n        dns_ttl_ms: {ttl}"),
        );
        let r = invoke(&scene, &traffic, EMPTY, &["run"], 0);
        assert_eq!(r["routes"]["a.get"]["failures"], failed);
    }
}
#[test]
fn replica_capacity_and_persistent_sessions_are_local_to_each_client() {
    let scene = PAIR.replace("workers: 8", "replicas: 2\n    workers: 8");
    let traffic = one("{id: c0001, target: b.get, count: 2}");
    for algorithm in ["round_robin", "least_outstanding_requests", "random"] {
        let scene = scene.replace(
            "timeout_ms: 10",
            &format!("timeout_ms: 10\n        balance: {algorithm}"),
        );
        let snap = || {
            invoke(
                &scene,
                &traffic,
                EMPTY,
                &["replay", "--scenario", "demo", "--at", "0ms"],
                0,
            )
        };
        let r = snap();
        assert_eq!(r, snap());
        let a = &r["snapshot"]["actors"];
        let left = a["b-0"]["busy"].as_u64().unwrap();
        let right = a["b-1"]["busy"].as_u64().unwrap();
        assert_eq!(left + right, 2);
        if algorithm != "random" {
            assert_eq!(left, 1);
        }
    }
}

#[test]
fn each_demo_has_a_passing_control_and_a_specific_failure() {
    for (name, route, failures, check) in [
        (
            "scale",
            "checkout.price",
            970,
            "database_connection_utilization catalog-0",
        ),
        (
            "retry",
            "checkout.submit",
            100,
            "latency_below_timeout gateway.reserve",
        ),
        ("tail", "home.page", 0, "user.homepage_slo home.page"),
    ] {
        let file = |input: &str| {
            fs::read_to_string(format!("tests/fixtures/{name}/{input}.yaml")).unwrap()
        };
        let run = |scene: &str, code| {
            invoke(
                scene,
                &file("scenarios"),
                &file("invariants"),
                &["run"],
                code,
            )
        };
        let control = run(&file("control"), 0);
        let candidate = if name == "tail" {
            invoke(
                &file("scene"),
                &file("scenarios"),
                &file("invariants"),
                &[
                    "run",
                    "--baseline-scene",
                    "tests/fixtures/tail/control.yaml",
                ],
                1,
            )
        } else {
            run(&file("scene"), 1)
        };
        assert_eq!(control["routes"][route]["failures"], 0);
        assert_eq!(control["requests"], candidate["requests"]);
        assert_eq!(candidate["routes"][route]["failures"], failures);
        assert!(candidate["violations"][check].is_object());
        match name {
            "scale" => {
                assert_eq!(control["peak_connections"]["catalog-0"], 116);
                assert_eq!(candidate["peak_connections"]["catalog-0"], 400);
                assert_eq!(
                    candidate["routes"]["catalog.read"]["reasons"]["connection_limit"],
                    1370
                );
            }
            "retry" => {
                assert_eq!(
                    candidate["routes"]["stock.hold"]["reasons"]["cancelled"],
                    100
                );
                assert_eq!(candidate["routes"]["stock.hold"]["reasons"]["timeout"], 100);
                let short = run(
                    &file("scene").replace("timeout_ms: 4000", "timeout_ms: 1500"),
                    1,
                );
                assert_eq!(short["routes"][route]["failures"], 0);
                assert_eq!(short["violations"].as_object().unwrap().len(), 1);
                assert!(short["violations"]["latency_below_timeout stock.hold"].is_object());
            }
            "tail" => {
                assert_eq!(candidate["routes"][route]["p99_ms"], 150);
                assert_eq!(control["routes"][route]["p99_ms"], 5);
                assert_eq!(candidate["violations"].as_object().unwrap().len(), 1);
                for dst in ["offers", "profile", "reviews", "stock"] {
                    assert_eq!(candidate["routes"][format!("{dst}.get")]["p99_ms"], 5);
                }
                // Independent discrete draws. Six binomial standard deviations.
                let expected = 1.0 - 0.992_f64.powi(4);
                let slow: f64 = candidate["violations"][check]["evidence"]
                    .as_str()
                    .unwrap()
                    .split_whitespace()
                    .nth(3)
                    .unwrap()
                    .parse()
                    .unwrap();
                assert!(
                    (slow / 100_000.0 - expected).abs()
                        < 6.0 * (expected * (1.0 - expected) / 100_000.0).sqrt()
                );
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn sustained_saturation_resets_and_empty_latency_is_not_success() {
    let scene = "actors:
  - id: a
    name: a
    workers: 1
    queue: {capacity: 1}
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 1000, p100: 1000}}]";
    let work = "scenarios: [{name: demo, duration: 1ms, workload: [{id: w0001, journey: a.get, rps: 2000}]}]";
    let result = invoke(scene, work, EMPTY, &["run"], 1);
    assert_eq!(
        result["violations"]["worker_utilization a-0"]["first_ms"],
        1000
    );
    // The second request arrived 0.5ms after the first. Its queue
    // residence of 999.5ms falls short of a full second.
    assert!(result["violations"]["queue_utilization a-0"].is_null());
    let sustained = invoke(&scene.replace("1000", "1000.5"), work, EMPTY, &["run"], 1);
    assert_eq!(
        sustained["violations"]["queue_utilization a-0"]["first_ms"],
        1000.5
    );
    let work = work.replace("2000", "1000, timeout_ms: 5");
    let checks = "invariants: [{name: app, target: a.get, metric: latency, window: 10ms, percentile: 99, max: 1ms}]";
    let result = invoke(scene, &work, checks, &["run"], 1);
    assert!(!result["insufficient"].as_array().unwrap().is_empty());
    assert_eq!(result["routes"]["a.get"]["p99_ms"], Value::Null);
}
#[test]
fn retries_include_backoff_and_network_in_execution() {
    let scene=PAIR.replacen("p0: 2, p100: 2","p0: 4, p100: 4",1).replace("timeout_ms: 10","network_ms: 2\n        timeout_ms: 4\n        retry: {max_attempts: 3, initial_delay_ms: 2, backoff: linear}");
    let result = invoke(
        &scene,
        &one("{id: c0001, target: b.get}"),
        EMPTY,
        &["run"],
        1,
    );
    // Each try loses the tie at t+4. Backoffs are 2 and 4.
    assert_eq!(result["tick_ms"], 18);
    assert_eq!(result["routes"]["b.get"]["attempts"], 3);
    assert_eq!(result["routes"]["a.get"]["failures"], 1);
}

#[test]
fn all_attempts_observe_the_same_per_replica_worker_reduction() {
    let work = one("{id: c0001, target: b.get}").replace("1000", "2000")
        + "\n    events: [{target: b, at: 0ms, duration: 1ms, workers: 1}]";
    let scene = PAIR.replace("workers: 8", "workers: 8\n    queue: {capacity: 1}");
    let result = invoke(&scene, &work, EMPTY, &["run"], 3);
    // The second call waits from 0.5ms to 1ms, then runs for 2ms.
    assert_eq!(result["routes"]["b.get"]["p99_ms"], 2.5);
}

#[test]
fn passing_checks_still_report_user_visible_errors_without_an_availability_slo() {
    let work = one("{id: c0001, target: b.get}")
        + "\n    events: [{target: b, at: 0ms, duration: 1ms, unavailable_replicas: 1}]";
    let r = invoke(PAIR, &work, EMPTY, &["run"], 3);
    assert!(r["violations"].as_object().unwrap().is_empty());
    assert_eq!(r["failed_requests"], 1);
    assert_eq!(r["requests"], 1);
    assert_eq!(r["routes"]["b.get"]["reasons"]["unavailable"], 1);
}

#[test]
fn disabled_branch_does_not_hide_a_second_live_path() {
    let scene = include_str!("fixtures/retry/scene.yaml").replace(
        "timeout_ms: 5000",
        "timeout_ms: 20000\n    propagate_deadline: true",
    );
    let work = "scenarios:
  - name: demo
    duration: 1s
    workload: [{id: w0001, journey: checkout.submit, rps: 10, timeout_ms: 5000}]
    journeys:
      - entry: checkout.submit
        calls: [{id: c0001, target: gateway.reserve, probability_ppm: 0}, {id: c0002, target: gateway.reserve}]
      - entry: gateway.reserve
        calls: [{id: c0001, target: stock.hold}]";
    let check = ["run", "--validate-only"];
    let excluded = work.replace(", {id: c0002, target: gateway.reserve}", "");
    let skipped = invoke(&scene, &excluded, EMPTY, &check, 0);
    assert_eq!(skipped["configuration"]["occurrences"], 0);
    let r = invoke(&scene, work, EMPTY, &check, 1);
    let violations = &r["configuration"]["violations"];
    for path in [
        "client -> checkout.submit -> gateway.reserve",
        "checkout.submit -> gateway.reserve -> stock.hold",
    ] {
        assert_eq!(
            violations[format!("retry_budget_fits_deadline {path}")]["occurrences"],
            1
        );
    }
}

#[test]
fn the_first_observable_slo_violation_is_replayable() {
    let check = "invariants: [{name: quick, target: a.get, metric: latency, window: 1ms, percentile: 99, max: 1ms}]";
    let key = "user.quick a.get";
    let run = invoke(PAIR, &one("{id: c0001, target: b.get}"), check, &["run"], 1);
    let at = &run["violations"][key]["first_ms"];
    assert_eq!(at, 2);
    let inspect = |t: &str| {
        invoke(
            PAIR,
            &one("{id: c0001, target: b.get}"),
            check,
            &["replay", "--scenario", "demo", "--at", t],
            0,
        )
    };
    assert_eq!(inspect("2ms")["violations"][key], run["violations"][key]);
    assert!(inspect("1ms")["violations"][key].is_null());
}
