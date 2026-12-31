//! Configuration findings are independent of whether the offered load
//! happens to realize a particular failure.
mod support;
use support::{invoke, invoke_all};

const EMPTY: &str = "invariants: []";
const DB_KEY: &str = "database_pools_fit_capacity store";
const DB: &str = "
actors:
  - id: api
    name: api
    replicas: 3
    workers: 4
    routes: [{id: page, endpoint_name: page, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
    connections:
      - {target: store, protocol: postgres_simple, timeout_ms: 20, pool: {size: 30}}
  - id: reporting
    name: reporting
    replicas: 2
    workers: 4
    routes: [{id: report, endpoint_name: report, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
    connections:
      - {target: store, protocol: postgres_simple, timeout_ms: 20, pool: {size: 5}}
  - id: store
    name: store
    workers: 100
    max_connections: 100
    operations: [{id: read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 1, p100: 1}}]
";
const TRAFFIC: &str = "
scenarios:
  - name: one
    duration: 100ms
    workload: [{id: w0001, journey: api.page, rps: 100}]
    journeys: [{entry: api.page, calls: [{id: c0001, target: store.read, count: 2}]}]";

#[test]
fn shared_pools_count_once_and_idle_clients_still_own_their_capacity() {
    // Two queries share one pool. Reporting has no calls.
    for (limit, code) in [(101, 0), (100, 0), (99, 1)] {
        let scene = DB.replace("max_connections: 100", &format!("max_connections: {limit}"));
        let valid =
            &invoke(&scene, TRAFFIC, EMPTY, &["run", "--validate-only"], code)["configuration"];
        let run = invoke(&scene, TRAFFIC, EMPTY, &["run"], code);
        let db = &valid["database_capacity"]["store"];
        assert_eq!(db["pool_ceiling"], 100);
        assert_eq!(db["clients"]["api"]["replicas"], 3);
        assert_eq!(db["clients"]["reporting"]["size"], 5);
        assert_eq!(db["session_limit"], limit);
        assert_eq!(db["headroom"], limit - 100);
        assert_eq!(db["configured_overcommit"], limit < 100);
        assert_eq!(db["unsatisfiable_minimums"], false);
        assert_eq!(run["database_capacity"], valid["database_capacity"]);
        assert_eq!(run["failed_requests"], 0);
        assert_eq!(run["peak_connections"]["store-0"], 6);
        assert_eq!(run["violations"], valid["violations"]);
        if code == 1 {
            let f = &valid["violations"][DB_KEY];
            assert_eq!(f["occurrences"], 1);
            assert!(f["first_ms"].is_null());
            let why = f["evidence"].as_str().unwrap();
            assert!(
                why.contains("100")
                    && why.contains("99")
                    && why.contains("api")
                    && why.contains("reporting")
            );
        }
    }
}

#[test]
fn an_impossible_minimum_fails_even_before_the_first_arrival() {
    let full = DB
        .replace("size: 30", "size: 30, min_size: 30")
        .replace("size: 5", "size: 5, min_size: 5")
        .replace("max_connections: 100", "max_connections: 99");
    let empty = TRAFFIC.replace("rps: 100", "rps: 1");
    let valid = &invoke(&full, &empty, EMPTY, &["run", "--validate-only"], 1)["configuration"];
    let run = invoke(&full, &empty, EMPTY, &["run"], 1);
    assert_eq!(run["requests"], 1);
    assert_eq!(valid["violations"][DB_KEY], run["violations"][DB_KEY]);
    assert_eq!(valid["database_capacity"]["store"]["minimum_sessions"], 100);
    assert_eq!(
        valid["database_capacity"]["store"]["unsatisfiable_minimums"],
        true
    );
    assert_eq!(valid["occurrences"], 1);
    assert!(
        valid["violations"][DB_KEY]["evidence"]
            .as_str()
            .unwrap()
            .contains("minimum")
    );
}

const CHAIN: &str = "
actors:
  - id: a
    name: a
    workers: 8
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2500, p100: 2500}}]
    connections:
      - {target: b, protocol: http1, timeout_ms: 5000, propagate_deadline: true, pool: {size: 8}}
  - id: b
    name: b
    workers: 8
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2500, p100: 2500}, on_disconnect: continue}]
    connections:
      - {target: c, protocol: http1, timeout_ms: 3000, propagate_deadline: true, retry: {max_attempts: 2}, pool: {size: 8}}
  - id: c
    name: c
    workers: 8
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2500, p100: 2500}}]";
const JOURNEY: &str = "
scenarios:
  - name: one
    duration: 1ms
    workload: [{id: w0001, journey: a.get, rps: 1000}]
    journeys:
      - {entry: a.get, calls: [{id: c0001, target: b.get}]}
      - {entry: b.get, calls: [{id: c0001, target: c.get}]}";
const RETRY: &str = "retry_budget_fits_deadline a.get -> b.get -> c.get";

#[test]
fn forwarding_limits_detached_work_but_cannot_rescue_the_callers_deadline() {
    let slow =
        format!("{JOURNEY}\n    events: [{{target: c, at: 0ms, duration: 1ms, extra_ms: 1000}}]");
    for forward in [true, false] {
        let scene = CHAIN.replace(
            "propagate_deadline: true",
            &format!("propagate_deadline: {forward}"),
        );
        let v = invoke(&scene, JOURNEY, EMPTY, &["run", "--validate-only"], 1);
        let f = &v["configuration"]["violations"][RETRY];
        assert_eq!(f["occurrences"], 1);
        let why = f["evidence"].as_str().unwrap();
        assert!(why.contains("6000ms") && why.contains("5000ms"), "{why}");
        assert_eq!(why.contains("2000ms"), forward, "{why}");
        let plan = invoke_all(&scene, JOURNEY, EMPTY, &["plan"], 0);
        assert_eq!(
            &plan["worst_case_configuration"]["one"]["violations"][RETRY],
            f
        );
        let healthy = invoke(&scene, JOURNEY, EMPTY, &["run"], 1);
        assert_eq!(healthy["failed_requests"], 0);
        assert_eq!(&healthy["violations"][RETRY], f);
        let r = invoke(&scene, &slow, EMPTY, &["run"], 1);
        assert_eq!(&r["violations"][RETRY], f);
        assert_eq!(r["failed_requests"], 1);
        assert_eq!(r["routes"]["c.get"]["attempts"], 2);
        assert_eq!(
            r["routes"]["b.get"]["detached_ms"],
            if forward { 0 } else { 500 }
        );
        assert_eq!(r["tick_ms"], if forward { 5000 } else { 5500 });
    }
}

#[test]
fn conditional_paths_expose_budgets_even_when_inactive() {
    for branch in ["b", "c"] {
        let optional = JOURNEY.replace(
            &format!("target: {branch}.get"),
            &format!("target: {branch}.get, probability_ppm: 1"),
        );
        let valid = invoke(CHAIN, &optional, EMPTY, &["run", "--validate-only"], 1);
        let run = invoke(CHAIN, &optional, EMPTY, &["run"], 1);
        assert_eq!(valid["configuration"]["violations"], run["violations"]);
        assert_eq!(run["routes"]["c.get"]["attempts"], 0);
        let finding = &run["violations"][RETRY];
        assert_eq!(finding["occurrences"], 1);
        assert!(
            finding["evidence"]
                .as_str()
                .unwrap()
                .contains("Conditional")
        );
        let skipped = optional.replace("probability_ppm: 1", "probability_ppm: 0");
        let v = invoke(CHAIN, &skipped, EMPTY, &["run", "--validate-only"], 0);
        assert_eq!(v["configuration"]["occurrences"], 0);
    }
}

#[test]
fn backoff_has_a_cap_and_acquisition_and_network_are_inside_the_timer() {
    // At 5 attempts the maximum backoffs are 5, 10, 15, 15. Network
    // and pool waits are included in each 3000 ms timeout.
    let scene = CHAIN.replace("max_attempts: 2", "max_attempts: 5, backoff: exponential, initial_delay_ms: 5, max_delay_ms: 15, jitter: full")
                     .replace("timeout_ms: 3000","network_ms: 7, timeout_ms: 3000")
                     .replace("pool: {size: 8}", "pool: {size: 8, queue_capacity: 1, acquire_timeout_ms: 50}");
    for deadline in [15_044, 15_045] {
        let scene = scene.replace("timeout_ms: 5000", &format!("timeout_ms: {deadline}"));
        let valid = invoke(
            &scene,
            JOURNEY,
            EMPTY,
            &["run", "--validate-only"],
            i32::from(deadline < 15_045),
        );
        if deadline < 15_045 {
            let why = valid["configuration"]["violations"][RETRY]["evidence"]
                .as_str()
                .unwrap();
            assert!(
                why.contains("45ms backoff") && why.contains("15045ms") && why.contains("2999ms"),
                "{why}"
            );
        }
    }
}

#[test]
fn duplicate_edges_with_shared_prerequisites_reserve_the_longest_chain_once() {
    // Two 1000ms prerequisites run concurrently after the first call.
    // Copies of the terminal call each wait for both. The longest path
    // includes three timers and no repeated segments.
    let steps = "{target: c.get, id: first}, {target: c.get, id: left, after: [first]}, {target: c.get, id: right, after: [first]}, {id: c0004, target: c.get, count: 3, after: [left, right]}, {id: c0005, target: c.get, after: [left, right]}";
    let journey = JOURNEY.replace("{id: c0001, target: c.get}", steps);
    for deadline in [2999, 3000] {
        let scene = CHAIN
            .replace("max_attempts: 2", "max_attempts: 1")
            .replace("timeout_ms: 3000", "timeout_ms: 1000")
            .replace("timeout_ms: 5000", &format!("timeout_ms: {deadline}"));
        let valid = invoke(
            &scene,
            &journey,
            EMPTY,
            &["run", "--validate-only"],
            i32::from(deadline < 3000),
        );
        if deadline < 3000 {
            let f = &valid["configuration"]["violations"][RETRY];
            assert_eq!(f["occurrences"], 1);
            let why = f["evidence"].as_str().unwrap();
            assert!(
                why.contains("2000ms for prerequisites + 1 x 1000ms + 0ms backoff = 3000ms."),
                "{why}"
            );
        }
    }
}

#[test]
fn a_plan_filters_scenarios_before_projecting_checks() {
    let journeys = format!(
        "{JOURNEY}\n  - name: idle\n    duration: 1ms\n    workload: [{{id: w0001, journey: a.get, rps: 1000}}]"
    );
    let all = invoke_all(CHAIN, &journeys, EMPTY, &["plan"], 0);
    let some = invoke_all(CHAIN, &journeys, EMPTY, &["plan", "--scenario", "idle"], 0);
    let planned = &some["worst_case_configuration"];
    assert_eq!(planned.as_object().unwrap().len(), 1);
    assert_eq!(planned["idle"]["occurrences"], 0);
    assert_eq!(planned["idle"], all["worst_case_configuration"]["idle"]);
    assert_eq!(all["worst_case_configuration"]["one"]["occurrences"], 1);
}

#[test]
fn placement_can_exhaust_a_single_database_even_when_the_fleet_fits() {
    // All nine client routers start with their cursor on store-0. Over
    // two ticks, the first three refusals advance those routers to store-1.
    let scene = DB.replace("replicas: 3", "replicas: 9")
        .replace("size: 30","size: 1")
        .replace("max_connections: 100", "replicas: 2\n    max_connections: 6")
        .replace("    connections:\n      - {target: store, protocol: postgres_simple, timeout_ms: 20, pool: {size: 5}}\n","");
    let work = TRAFFIC
        .replace("duration: 100ms", "duration: 2ms")
        .replace("rps: 100", "rps: 9000")
        .replace("count: 2", "count: 1");
    let mut previous = None;
    for balance in ["round_robin", "least_outstanding_requests"] {
        let config = scene.replace(
            "target: store,",
            &format!("target: store, balance: {balance},"),
        );
        let valid = &invoke(&config, &work, EMPTY, &["run", "--validate-only"], 0)["configuration"];
        let capacity = &valid["database_capacity"]["store"];
        assert_eq!(capacity["pool_ceiling"], 9);
        assert_eq!(capacity["session_limit"], 12);
        assert_eq!(capacity["single_replica_overcommit_possible"], true);
        if let Some(other) = previous {
            assert_eq!(valid, &other);
        }
        previous = Some(valid.clone());
        // Every one-slot client pool reaches full occupancy in both runs.
        let sweep = invoke_all(&config, &work, EMPTY, &["explore"], 1);
        let row = &sweep["configurations"][0];
        let r = &row["reports"][0];
        let refused = row["capacity"]["store"]["refusals"].as_u64().unwrap();
        let x = r["peak_connections"]["store-0"].as_u64().unwrap();
        let y = r["peak_connections"]["store-1"].as_u64().unwrap();
        if balance == "round_robin" {
            assert_eq!((refused, x, y), (3, 6, 3));
        }
        // With client-local tie breaking, each side can admit at most six.
        // Each refused first attempt corresponds to a full server.
        assert!(x <= 6 && y <= 6 && x + y <= 9);
        if refused > 0 {
            assert_eq!(x.max(y), 6);
        }
        assert_eq!(r["failed_requests"], refused);
        assert_eq!(r["database_capacity"], valid["database_capacity"]);
        assert!(r["violations"][DB_KEY].is_null());
        assert_eq!(
            r["violations"]["connection_pool_utilization api-0 -> store"]["first_ms"],
            0
        );
    }
}

#[test]
fn checking_both_synchronized_corners_misses_a_mixed_deployment() {
    // At (1,1) and (3,3), api and reporting fit: 40/50 and 100/150.
    // The independently legal (3,1) deployment can demand 100 of 50.
    let scene = DB
        .replace("replicas: 3", "replicas: {min: 1, max: 3}")
        .replace(
            "max_connections: 100",
            "replicas: {min: 1, max: 3}\n    max_connections: 50",
        );
    let plan = invoke_all(&scene, TRAFFIC, EMPTY, &["plan"], 0);
    for corner in ["at_min", "at_max"] {
        assert_eq!(
            plan["capacity"]["store"][corner]["configured_overcommit"],
            false
        );
    }
    let potential = &plan["worst_case_configuration"]["one"]["violations"][DB_KEY];
    assert_eq!(potential["occurrences"], 1);
    let sweep = invoke_all(&scene, TRAFFIC, EMPTY, &["explore"], 1);
    assert_eq!(sweep["failed"], 2);
    for row in sweep["configurations"].as_array().unwrap() {
        let n = row["replicas"]["api"].as_u64().unwrap();
        let db = row["replicas"]["store"].as_u64().unwrap();
        let over = 30 * n + 10 > 50 * db;
        let r = &row["reports"][0];
        assert_eq!(r["failed_requests"], 0);
        assert_eq!(r["violations"][DB_KEY].is_object(), over);
        assert_eq!(row["status"], if over { "failed" } else { "passed" });
        if n == 3 && db == 1 {
            assert_eq!(potential, &r["violations"][DB_KEY]);
        }
    }
}

#[test]
fn optional_and_repeated_calls_do_not_mask_a_larger_required_reservation() {
    // All three declarations use the same connection. Report the largest
    // required span, once, regardless of which declaration appears first.
    // The first step reserves 6s, its successor reserves 12s in
    // total and the optional third call would need 18s.
    let optional = "{id: c0001, target: c.get, probability_ppm: 100, after: [last]}";
    let first = "{target: c.get, id: first}";
    let last = "{target: c.get, id: last, after: [first]}";
    for order in [
        [optional, first, last],
        [first, last, optional],
        [last, optional, first],
    ] {
        let work = JOURNEY.replace("{id: c0001, target: c.get}", &order.join(", "));
        let valid = &invoke(CHAIN, &work, EMPTY, &["run", "--validate-only"], 1)["configuration"];
        assert_eq!(valid["occurrences"], 1);
        let why = valid["violations"][RETRY]["evidence"].as_str().unwrap();
        assert!(!why.contains("Conditional"), "{why}");
        assert!(why.contains("= 12000ms."), "{why}");
    }
}

#[test]
fn an_optional_call_can_be_the_only_path_that_exceeds_the_budget() {
    let scene = CHAIN.replace("timeout_ms: 5000", "timeout_ms: 6000");
    let mandatory = invoke(&scene, JOURNEY, EMPTY, &["run", "--validate-only"], 0);
    assert_eq!(mandatory["configuration"]["occurrences"], 0);
    let work = JOURNEY.replace(
        "{id: c0001, target: c.get}",
        "{target: c.get, id: first}, {id: c0002, target: c.get, probability_ppm: 1, after: [first]}",
    );
    let v = invoke(&scene, &work, EMPTY, &["run", "--validate-only"], 1);
    let why = v["configuration"]["violations"][RETRY]["evidence"]
        .as_str()
        .unwrap();
    assert!(
        why.contains("Conditional") && why.contains("= 12000ms."),
        "{why}"
    );
}

#[test]
fn configured_limits_and_backoffs_can_exceed_u32() {
    let scene = CHAIN
        .replace("timeout_ms: 5000", "timeout_ms: 86400000")
        .replace("timeout_ms: 3000", "timeout_ms: 86400000")
        .replace(
            "max_attempts: 2",
            "max_attempts: 32, initial_delay_ms: 86400000, max_delay_ms: 86400000",
        );
    let v = invoke(&scene, JOURNEY, EMPTY, &["run", "--validate-only"], 1);
    let why = v["configuration"]["violations"][RETRY]["evidence"]
        .as_str()
        .unwrap();
    assert!(
        why.contains("5443200000ms") && why.contains(" 0ms remain"),
        "{why}"
    );
    let big = DB
        .replace("replicas: 3", "replicas: 5000")
        .replace("size: 30", "size: 1000000");
    let v = invoke(&big, TRAFFIC, EMPTY, &["run", "--validate-only"], 1);
    assert_eq!(
        v["configuration"]["database_capacity"]["store"]["pool_ceiling"],
        5_000_000_010u64
    );
}

#[test]
fn receiver_cancellation_delay_matters_only_without_a_visible_deadline() {
    let slow =
        format!("{JOURNEY}\n    events: [{{target: c, at: 0ms, duration: 1ms, extra_ms: 1000}}]");
    let scene = CHAIN
        .replace("on_disconnect: continue", "on_disconnect: cancel")
        .replace("timeout_ms: 5000", "timeout_ms: 5000, cancel_ms: 250");
    for visible in [false, true] {
        let config = scene.replacen(
            "propagate_deadline: true",
            &format!("propagate_deadline: {visible}"),
            1,
        );
        let v = invoke(&config, &slow, EMPTY, &["run", "--validate-only"], 1);
        let r = invoke(&config, &slow, EMPTY, &["run"], 1);
        let f = &v["configuration"]["violations"][RETRY];
        assert_eq!(&r["violations"][RETRY], f);
        let why = f["evidence"].as_str().unwrap();
        assert_eq!(why.contains("250ms"), !visible, "{why}");
        assert_eq!(
            r["routes"]["b.get"]["detached_ms"],
            if visible { 0 } else { 250 }
        );
    }
}

#[test]
fn self_pool_can_maximize_full_and_minimum_excess_at_different_replica_counts() {
    let scene = "
actors:
  - id: api
    name: api
    workers: 4
    replicas: {min: 1, max: 2}
    routes: [{id: page, endpoint_name: page, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
    connections:
      - {target: store, protocol: postgres_simple, timeout_ms: 20, pool: {size: 5, min_size: 5}}
  - id: store
    name: store
    workers: 10
    replicas: {min: 1, max: 2}
    max_connections: 10
    operations: [{id: read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 1, p100: 1}}]
    connections:
      - {target: store, protocol: postgres_simple, timeout_ms: 20, pool: {size: 11, min_size: 1}}
";
    let plan = invoke_all(scene, TRAFFIC, EMPTY, &["plan"], 0);
    let bounds = &plan["capacity"]["store"];
    // Full excess = 5a + d. Warm excess = 5a - 9d.
    for (name, replicas, demand, limit) in [
        ("worst_case", "store=2", 12, 20),
        ("worst_case_minimums", "store=1", 11, 10),
    ] {
        let c = invoke(
            scene,
            TRAFFIC,
            EMPTY,
            &[
                "run",
                "--validate-only",
                "--replicas",
                "api=2",
                "--replicas",
                replicas,
            ],
            1,
        );
        let point = &c["configuration"]["database_capacity"]["store"];
        assert_eq!(point["minimum_sessions"], demand);
        assert_eq!(point["session_limit"], limit);
        assert_eq!(point["unsatisfiable_minimums"], demand > limit);
        assert_eq!(&bounds[name], point);
        if demand > limit {
            assert_eq!(
                plan["worst_case_configuration"]["one"]["violations"][DB_KEY],
                c["configuration"]["violations"][DB_KEY]
            );
        }
    }
    let pinned = invoke_all(scene, TRAFFIC, EMPTY, &["plan", "--replicas", "store=2"], 0);
    assert_eq!(
        pinned["capacity"]["store"]["worst_case_minimums"]["unsatisfiable_minimums"],
        false
    );
    assert!(
        pinned["worst_case_configuration"]["one"]["violations"][DB_KEY]["evidence"]
            .as_str()
            .unwrap()
            .contains("Full pools")
    );
}

#[test]
fn configuration_evidence_preserves_a_picosecond_beyond_three_hours() {
    for (wait, code) in [("10800000", 0), ("10800000.000000001", 1)] {
        let scene = DB.replace(
            "timeout_ms: 20, pool: {size: 30}",
            &format!("timeout_ms: 10800000, pool: {{size: 30, queue_capacity: 1, acquire_timeout_ms: {wait}}}"),
        );
        let report = invoke(&scene, TRAFFIC, EMPTY, &["run", "--validate-only"], code);
        let failures = report["configuration"]["violations"].as_object().unwrap();
        if code == 1 {
            assert_eq!(failures.len(), 1);
            assert_eq!(
                failures.values().next().unwrap()["evidence"],
                "Pool wait 10800000.000000001ms exceeds the 10800000ms timeout"
            );
        } else {
            assert!(failures.is_empty());
        }
    }
}
