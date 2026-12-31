mod support;
use std::fs;
use support::invoke;

#[test]
fn same_workload_exposes_three_previously_invisible_checkout_failures() {
    // At 5/ms, 100ms with no free workers costs 500 checkouts.
    // 40 free DB slots serve 40 out of every 80 checkouts per 20ms.
    // At 10/ms, only the 200ms pricing slowdown breaks the serial path.
    for (case, scenario, at, expected, target, reason) in [
        (
            "cancel",
            "burst",
            "199.99ms",
            500,
            "catalog.price",
            "queue_full",
        ),
        (
            "warm",
            "morning",
            "10ms",
            5000,
            "orders.insert",
            "connection_limit",
        ),
        (
            "chain",
            "promotion",
            "500ms",
            2000,
            "checkout.submit",
            "timeout",
        ),
    ] {
        let read = |file| fs::read_to_string(format!("tests/fixtures/{case}/{file}.yaml")).unwrap();
        let (scene, work, rules, control) = (
            read("scene"),
            read("scenarios"),
            read("invariants"),
            read("control"),
        );
        let (old_scene, old_work) = if case == "chain" {
            (&scene, &control)
        } else {
            (&control, &work)
        };
        let before = invoke(
            old_scene,
            old_work,
            &rules,
            &["run"],
            i32::from(matches!(case, "cancel" | "warm")),
        );
        let after = invoke(&scene, &work, &rules, &["run"], 1);
        for r in [&before, &after] {
            assert_eq!(r["routes"]["checkout.submit"]["attempts"], 10000);
            assert_eq!(r["operation_ms"], r["occupancy_ms"]);
        }
        assert_eq!(before["routes"]["checkout.submit"]["failures"], 0);
        assert_eq!(after["routes"]["checkout.submit"]["failures"], expected);
        assert_eq!(after["routes"][target]["reasons"][reason], expected);
        assert_eq!(
            after["violations"]["user.checkout_availability checkout.submit"]["occurrences"],
            1
        );
        let frame = invoke(
            &scene,
            &work,
            &rules,
            &["replay", "--scenario", scenario, "--at", at],
            0,
        );
        let actors = &frame["snapshot"]["actors"];
        let live = frame["snapshot"]["requests"].as_array().unwrap();
        match case {
            "cancel" => {
                assert_eq!(actors["search-0"]["busy"], 0);
                assert_eq!(actors["catalog-0"]["busy"], 1000);
                assert_eq!(live.len(), 1000);
                for r in live {
                    let done = r["caller_done_ms"].as_f64().unwrap();
                    let cancel = r["cancel_at_ms"].as_f64().unwrap();
                    assert!((cancel - done - 100.).abs() < 1e-10);
                    assert_eq!(r["route"], "catalog.suggest");
                }
                assert_eq!(after["routes"]["catalog.suggest"]["detached_ms"], 100_000);
            }
            "warm" => {
                // Both configurations allow 800 connections against 400.
                // Only the warm minimums cause refused checkouts here.
                assert_eq!(before["database_capacity"]["orders"]["pool_ceiling"], 800);
                assert_eq!(before["database_capacity"]["orders"]["minimum_sessions"], 0);
                assert_eq!(
                    after["database_capacity"]["orders"]["minimum_sessions"],
                    360
                );
                assert_eq!(actors["orders-0"]["open"], 400);
                assert_eq!(actors["orders-0"]["busy"], 40);
                for i in 0..12 {
                    assert_eq!(
                        actors[format!("reports-{i}")]["pools"]["orders"]["idle"],
                        30
                    );
                }
            }
            "chain" => {
                let blocked: u64 = live
                    .iter()
                    .filter_map(|r| r["blocked_calls"]["payments.authorize"].as_u64())
                    .sum();
                assert_eq!(blocked, 600);
                assert_eq!(
                    frame["violations"]["latency_below_timeout checkout.submit"]["first_ms"],
                    500
                );
            }
            _ => unreachable!(),
        }
    }
}

const EMPTY: &str = "invariants: []";
const PATH: &str = "
actors:
  - id: a
    name: a
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
    connections:
      - {target: b, protocol: http1, timeout_ms: 2, pool: {size: 4}}
  - id: b
    name: b
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 0, p100: 0}, on_disconnect: continue}]
    connections:
      - {target: c, protocol: http1, propagate_deadline: true, timeout_ms: 20, pool: {size: 4}}
  - id: c
    name: c
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 10, p100: 10}}]";

fn traffic(calls: &str) -> String {
    format!(
        "scenarios:
  - name: demo
    duration: 20ms
    workload: [{{id: w0001, journey: a.get, rps: 1000, duration: 1ms}}]
    journeys:
      - {{entry: a.get, calls: [{{id: c0001, target: b.get}}]}}
      - {{entry: b.get, calls: [{calls}]}}"
    )
}

#[test]
fn forwarding_cannot_recover_a_deadline_the_caller_never_sent() {
    // B sends its own 20ms deadline to C. A's local 2ms timer does
    // not constrain C, whether B calls before or after A gave up.
    let w = traffic("{target: c.lookup, id: lookup}, {id: c0002, target: c.get, after: [lookup]}");
    for lookup in [0, 2, 4] {
        let scene = PATH.replace("latency_ms: {p0: 10, p100: 10}}", &format!("latency_ms: {{p0: 10, p100: 10}}}}, {{id: lookup, endpoint_name: lookup, protocol: http1, latency_ms: {{p0: {lookup}, p100: {lookup}}}}}"));
        let measured = 10 + lookup;
        let scene = scene
            .replace(
                "p0: 1, p100: 1}",
                &format!("p0: {measured}, p100: {measured}}}"),
            )
            .replacen(
                "p0: 0, p100: 0}",
                &format!("p0: {measured}, p100: {measured}}}"),
                1,
            );
        let r = invoke(&scene, &w, EMPTY, &["run"], 1);
        assert_eq!(r["routes"]["c.get"]["p99_ms"], 10);
        assert_eq!(r["routes"]["b.get"]["detached_ms"], 8 + lookup);
        assert!(r["violations"]["retry_budget_fits_deadline a.get -> b.get -> c.get"].is_object());
        let propagated =
            scene.replace("timeout_ms: 2,", "timeout_ms: 2, propagate_deadline: true,");
        let p = invoke(&propagated, &w, EMPTY, &["run"], 1);
        assert_eq!(p["routes"]["b.get"]["detached"], 0);
        assert_eq!(p["routes"]["c.get"]["attempts"], usize::from(lookup < 2));
        assert_eq!(p["routes"]["c.get"]["failures"], usize::from(lookup < 2));
    }
}

#[test]
fn a_late_reply_cannot_complete_its_retry_or_release_the_retrys_lease() {
    // First call times out at 2 and releases its HTTP connection, retaining a worker
    // until 5. The retry returns at 3. At 4 the old deadline is stale.
    let scene = PATH
        .replace("timeout_ms: 2,", "timeout_ms: 2, retry: {max_attempts: 2},")
        .replace(
            "latency_ms: {p0: 0, p100: 0}, on_disconnect: continue",
            "latency_ms: {p0: 1, p100: 1}, on_disconnect: continue",
        );
    let w = traffic("").replace(
        "    journeys:",
        "    events: [{target: b, at: 0ms, duration: 1ms, extra_ms: 4}]\n    journeys:",
    );
    let snap = invoke(
        &scene,
        &w,
        EMPTY,
        &["replay", "--scenario", "demo", "--at", "2ms"],
        0,
    );
    assert_eq!(snap["snapshot"]["actors"]["b-0"]["busy"], 2);
    assert_eq!(snap["snapshot"]["actors"]["a-0"]["pools"]["b"]["busy"], 1);
    let r = invoke(&scene, &w, EMPTY, &["run"], 1);
    let a = &r["routes"]["a.get"];
    let b = &r["routes"]["b.get"];
    assert_eq!(a["completed"], 1);
    assert_eq!(a["p99_ms"], 3);
    assert_eq!(b["detached_ms"], 3);
    assert_eq!(b["completed"], 2);
    assert_eq!(b["failures"], 1);
    assert_eq!(r["operation_ms"], 9);
    assert_eq!(r["occupancy_ms"], 9);
}

#[test]
fn invalid_local_dependencies_stop_before_any_work_is_scheduled() {
    for (calls, reason) in [
        (
            "{id: c0001, target: c.get, start_after_ms: 1}",
            "start_after_ms",
        ),
        (
            "{id: c0001, target: c.get, after: [x]}",
            "unknown prerequisite",
        ),
        ("{target: c.get, id: x, after: [x]}", "cycle"),
        (
            "{target: c.get, id: x, after: [y]}, {target: c.get, id: y, after: [x]}",
            "cycle",
        ),
        (
            "{target: c.get, id: x}, {target: c.get, id: x}",
            "duplicate call id",
        ),
        (
            "{target: c.get, id: x}, {id: c0002, target: c.get, after: [x, x]}",
            "duplicate prerequisite",
        ),
        (
            "{target: c.get, id: x, probability_ppm: 0}, {id: c0002, target: c.get, after: [x]}",
            "must run unconditionally",
        ),
        ("{id: c0001, target: c.get, after: []}", "after length"),
    ] {
        let error = invoke(PATH, &traffic(calls), EMPTY, &["run", "--validate-only"], 2);
        assert!(error["error"].as_str().unwrap().contains(reason), "{error}");
    }
    for (scene, reason) in [
        (PATH.replace("continue", "defer"), "on_disconnect"),
        (
            PATH.replace("timeout_ms: 2,", "timeout_ms: 2, cancel_ms: 86400001,"),
            "cancel_ms",
        ),
    ] {
        let error = invoke(&scene, &traffic(""), EMPTY, &["run", "--validate-only"], 2);
        assert!(error["error"].as_str().unwrap().contains(reason), "{error}");
    }
}

#[test]
fn a_long_reservation_must_not_hide_the_budget_after_a_fast_result() {
    // The full 20ms reserved for B cannot fit, but the result is available
    // at 1ms. C can launch and its own unforwarded 40ms call is a risk.
    let scene = "
actors:
  - id: a
    name: a
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
    connections:
      - {target: b, protocol: http1, propagate_deadline: true, timeout_ms: 20, pool: {size: 4}}
      - {target: c, protocol: http1, propagate_deadline: true, timeout_ms: 1, pool: {size: 4}}
  - {id: b, name: b, workers: 4, routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 1, p100: 1}}]}
  - id: c
    name: c
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 0, p100: 0}}]
    connections:
      - {target: d, protocol: http1, timeout_ms: 40, pool: {size: 4}}
  - {id: d, name: d, workers: 4, routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 0, p100: 0}}]}";
    let w = "scenarios:
  - name: demo
    duration: 1ms
    workload: [{id: w0001, journey: a.get, rps: 1000, timeout_ms: 2}]
    journeys:
      - {entry: a.get, calls: [{target: b.get, id: quote}, {id: c0002, target: c.get, after: [quote]}]}
      - {entry: c.get, calls: [{id: c0001, target: d.get}]}";
    for work in [
        w.to_owned(),
        w.replace(
            "timeout_ms: 2}]",
            "timeout_ms: 1}, {id: w0002, journey: a.get, rps: 1000, timeout_ms: 3}]",
        ),
    ] {
        let r = invoke(scene, &work, EMPTY, &["run"], 1);
        assert_eq!(r["routes"]["d.get"]["attempts"], 1);
        let findings = r["violations"].as_object().unwrap();
        assert!(
            findings["retry_budget_fits_deadline a.get -> c.get -> d.get"]["evidence"]
                .as_str()
                .unwrap()
                .contains("allows 1ms")
        );
        // The clipped 20 ms reservation and the dependent call's
        // full reservation are still exposed before the deeper hop.
        for target in ["b", "c"] {
            let key = format!("retry_budget_fits_deadline client -> a.get -> {target}.get");
            assert_eq!(findings[&key]["occurrences"], 1);
        }
        assert_eq!(
            findings
                .keys()
                .filter(|k| k.starts_with("retry_budget_"))
                .count(),
            3
        );
    }
}

#[test]
fn shared_fanout_cannot_expand_into_unbounded_diagnostics() {
    // Each of 160 callers sets a different incoming edge. Each edge has
    // 160 downstream violations. Either scenario fits, both exceed 50k.
    use std::fmt::Write;
    let mut scene = String::from(
        "actors:
  - id: a
    name: a
    workers: 4
    connections: [{target: b, protocol: http1, timeout_ms: 2, pool: {size: 4}}]
    routes:
",
    );
    let mut downstream = String::new();
    let mut body = String::from("    duration: 1ms\n    workload:\n");
    let mut journeys = String::from("    journeys:\n");
    let mut calls = vec![];
    for i in 0..160 {
        writeln!(
            scene,
            "      - {{id: r{i}, endpoint_name: r{i}, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}"
        )
        .unwrap();
        writeln!(
            downstream,
            "      - {{id: op{i}, endpoint_name: op{i}, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}"
        )
        .unwrap();
        writeln!(body, "      - {{id: w{i:05}, journey: a.r{i}, rps: 1000}}").unwrap();
        writeln!(
            journeys,
            "      - {{entry: a.r{i}, calls: [{{id: c0001, target: b.get}}]}}"
        )
        .unwrap();
        calls.push(format!("{{id: c{i:05}, target: c.op{i}}}"));
    }
    scene.push_str(
        "  - id: b
    name: b
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 0, p100: 0}}]
    connections: [{target: c, protocol: http1, timeout_ms: 3, pool: {size: 4}}]
  - id: c
    name: c
    workers: 4
    routes:
",
    );
    scene.push_str(&downstream);
    writeln!(
        body,
        "{journeys}      - {{entry: b.get, calls: [{}]}}",
        calls.join(", ")
    )
    .unwrap();
    let work = format!("scenarios:\n  - name: one\n{body}  - name: two\n{body}");
    let r = invoke(&scene, &work, EMPTY, &["run", "--validate-only"], 2);
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("50000 violation keys")
    );
}
