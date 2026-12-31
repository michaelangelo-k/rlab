mod support;
use support::invoke;

const SCENE: &str = "
actors:
  - id: batch
    name: batch
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 3, p100: 3}}]
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 20
        pool: {size: 4}
  - id: web
    name: web
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 3, p100: 3}}]
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 20
        pool: {size: 8}
  - id: data
    name: data
    workers: 4
    max_connections: 2
    operations: [{id: read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 3, p100: 3}}]";

const WEB: &str = "
scenarios:
  - name: demo
    duration: 10ms
    workload: [{id: w0001, journey: web.get, rps: 1000, duration: 1ms}]
    journeys: [{entry: web.get, calls: [{id: c0001, target: data.read}]}]";

const EMPTY: &str = "invariants: []";

fn batch(pool: &str) -> String {
    SCENE.replace("size: 4", &format!("size: 4, {pool}"))
}

fn actors(scene: &str, traffic: &str, at: &str) -> serde_json::Value {
    invoke(
        scene,
        traffic,
        EMPTY,
        &["replay", "--scenario", "demo", "--at", at],
        0,
    )["snapshot"]["actors"]
        .take()
}

#[test]
fn unused_pool_can_consume_all_database_connections_before_the_first_request() {
    let cold = invoke(SCENE, WEB, EMPTY, &["run"], 1);
    assert_eq!(cold["database_capacity"]["data"]["pool_ceiling"], 12);
    assert_eq!(
        cold["database_capacity"]["data"]["unsatisfiable_minimums"],
        false
    );
    assert_eq!(
        cold["violations"]["database_pools_fit_capacity data"]["occurrences"],
        1
    );
    assert_eq!(cold["failed_requests"], 0);
    let warm = batch("min_size: 3");
    let hot = invoke(&warm, WEB, EMPTY, &["run"], 1);
    assert_eq!(hot["failed_requests"], 1);
    assert_eq!(hot["routes"]["data.read"]["reasons"]["connection_limit"], 1);
    let snap = actors(&warm, WEB, "0ms");
    assert_eq!(snap["data-0"]["open"], 2);
    assert_eq!(snap["data-0"]["busy"], 0);
    assert_eq!(snap["batch-0"]["pools"]["data"]["idle"], 2);
    assert_eq!(snap["batch-0"]["pools"]["data"]["warm_failures"], 1);
}

#[test]
fn idle_eviction_releases_capacity_at_the_exact_instant_other_pools_need_it() {
    // At 0 ms the batch takes both sessions. Queries return at 3 ms.
    // The web request at 5 ms finds two idle sessions unless one has expired.
    let traffic = "
scenarios:
  - name: demo
    duration: 10ms
    workload:
      - {id: w0001, journey: batch.get, rps: 2000, duration: 1ms}
      - {id: w0002, journey: web.get, rps: 1000, start: 5ms, duration: 1ms}
    journeys:
      - {entry: batch.get, calls: [{id: c0001, target: data.read}]}
      - {entry: web.get, calls: [{id: c0001, target: data.read}]}";
    for (idle, failures) in [(2, 0), (3, 1)] {
        let scene = batch(&format!("min_size: 1, idle_timeout_ms: {idle}"));
        let r = invoke(&scene, traffic, EMPTY, &["run"], 1); // occupancy reached 2/2
        assert_eq!(r["routes"]["web.get"]["failures"], failures);
        let snap = actors(&scene, traffic, "5ms");
        assert_eq!(snap["data-0"]["busy"], 1 - failures);
        assert_eq!(snap["batch-0"]["pools"]["data"]["idle"], 1 + failures);
    }
}

#[test]
fn excess_protects_the_floor_all_recycles_it_and_age_is_always_hard() {
    // Keep web.get local so only the warm pool opens database sessions.
    let traffic = WEB.split_once("journeys:").unwrap().0;
    for (policy, count) in [
        ("idle_timeout_ms: 2", 0),
        ("idle_timeout_ms: 2, idle_eviction: all", 2),
        (
            "idle_timeout_ms: 2, idle_eviction: excess, max_lifetime_ms: 2",
            2,
        ),
    ] {
        let scene = batch(&format!("min_size: 1, {policy}"));
        let snap = actors(&scene, traffic, "5ms");
        let p = &snap["batch-0"]["pools"]["data"];
        assert_eq!(p["idle"], 1);
        assert_eq!(p["retired"], count);
        assert_eq!(p["round_robin_cursor"], 1 + count);
        assert_eq!(snap["data-0"]["open"], 1);
    }
}

#[test]
fn lifetime_counts_from_open_and_never_terminates_an_in_flight_query() {
    let traffic = "
scenarios:
  - name: demo
    duration: 10ms
    workload:
      - {id: w0001, journey: batch.get, rps: 1000, duration: 1ms}
      - {id: w0002, journey: batch.get, rps: 1000, start: 4ms, duration: 1ms}
    journeys: [{entry: batch.get, calls: [{id: c0001, target: data.read}]}]";
    let scene = batch("max_lifetime_ms: 5").replace("max_connections: 2", "max_connections: 12");
    // The selected steady run has two calls. A random run can have none.
    let r = invoke(&scene, traffic, EMPTY, &["run"], 3);
    assert_eq!(r["requests"], 2);
    assert!(
        r["insufficient"][0]
            .as_str()
            .unwrap()
            .contains("no requests")
    );
    assert_eq!(r["failed_requests"], 0);
    let at_age = actors(&scene, traffic, "5ms");
    assert_eq!(at_age["data-0"]["busy"], 1);
    assert_eq!(at_age["data-0"]["open"], 1);
    let done = actors(&scene, traffic, "7ms");
    let p = &done["batch-0"]["pools"]["data"];
    assert_eq!(done["data-0"]["open"], 0);
    assert_eq!(p["round_robin_cursor"], 1);
    assert_eq!(p["retired"], 1);
}

#[test]
fn reuse_orders_pinned_sessions_independently_of_waiting_requests() {
    let traffic = WEB.replace("web.get", "batch.get");
    for (policy, replica) in [("", 1), (", reuse: lifo", 1), (", reuse: fifo", 0)] {
        let scene = batch(&format!("min_size: 2{policy}"))
            .replace("max_connections: 2", "replicas: 2\n    max_connections: 2");
        let snap = actors(&scene, &traffic, "1ms");
        assert_eq!(snap[format!("data-{replica}")]["busy"], 1);
        let pool = &snap["batch-0"]["pools"]["data"];
        assert_eq!(pool["idle"], 1);
        assert_eq!(pool["busy"], 1);
        assert_eq!(pool["round_robin_cursor"], 2);
    }
}

#[test]
fn invalid_policy_bounds_and_combinations_fail_before_execution() {
    for (config, field) in [
        ("min_size: 5", "min_size"),
        ("idle_timeout_ms: 0", "idle_timeout_ms"),
        ("max_lifetime_ms: 86400001", "max_lifetime_ms"),
        ("reuse: random", "reuse"),
        ("idle_eviction: all", "requires idle_timeout_ms"),
    ] {
        let r = invoke(&batch(config), WEB, EMPTY, &["run", "--validate-only"], 2);
        assert!(r["error"].as_str().unwrap().contains(field), "{r}");
    }
    let scene = batch("min_size: 11")
        .replace("size: 4", "size: 11")
        .replace("    name: batch", "    name: batch\n    replicas: 99998");
    let r = invoke(&scene, WEB, EMPTY, &["run", "--validate-only"], 2);
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("total minimum sessions")
    );
}
