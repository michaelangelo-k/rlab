//! Two routes can have identical inclusive measurements and different
//! dispatch times. The difference matters when both need the same worker.
mod support;

const SCENE: &str = "
actors:
  - id: root
    name: root
    workers: 10
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 170, p100: 170}}]
    connections:
      - {target: left, protocol: http1, timeout_ms: 300, pool: {size: 10}}
      - {target: gate, protocol: http1, timeout_ms: 300, pool: {size: 10}}
      - {target: right, protocol: http1, timeout_ms: 300, pool: {size: 10}}
  - id: gate
    name: gate
    workers: 10
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 70, p100: 70}}]
  - id: left
    name: left
    workers: 10
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 100, p100: 100}}]
    connections:
      - {target: shared, protocol: http1, timeout_ms: 150, pool: {size: 10}}
  - id: right
    name: right
    workers: 10
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 100, p100: 100}}]
    connections:
      - {target: shared, protocol: http1, timeout_ms: 150, pool: {size: 10}}
  - id: shared
    name: shared
    workers: 8
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 30, p100: 30}}]";

const TRAFFIC: &str = "
scenarios:
  - name: capacity_cut
    duration: 5s
    workload: [{id: w0001, journey: root.get, rps: 2, duration: 4500ms, timeout_ms: 700}]
    journeys:
      - entry: root.get
        calls:
          - {id: c0001, target: left.get}
          - {target: gate.get, id: gate}
          - {id: c0003, target: right.get, after: [gate]}
      - entry: left.get
        calls: [{id: c0001, target: shared.get}]
      - entry: right.get
        calls: [{id: c0001, target: shared.get}]
    events: [{at: 0ms, duration: 5s, target: shared, workers: 1}]";

const SLO: &str = "
invariants:
  - {name: availability, target: root.get, metric: success_rate, window: 5s, min: 100%}";

#[test]
fn mixed_dispatch_times_expose_a_shared_worker_collision() {
    // At 2 RPS, successive roots are 500ms apart. Within each root a
    // uniform lead leaves 70ms between the starts of the two 30ms calls.
    // With only left sequential it spends 100 - 30 = 70ms before dispatch.
    // Right finishes waiting for the gate at that exact instant.
    let report = support::invoke(SCENE, TRAFFIC, SLO, &["run"], 1);
    let evidence = &report["calibration"];
    assert_eq!(evidence["classification"], "conditional_vulnerability");
    let mut uniform = 0;
    let mut collision = 0;
    for run in evidence["runs"].as_array().unwrap() {
        if run["pattern"] != "steady" || run["repetition"] != 0 {
            continue;
        }
        let model = &evidence["models"][run["model"].as_u64().unwrap() as usize];
        let timing = &model["assumptions"];
        assert_eq!(run["requests"], 9);
        if timing["sequential_route"].is_null() {
            uniform += 1;
            assert_eq!(run["failed_requests"], 0);
        } else if timing["sequential_route"] == "left.get" {
            collision += 1;
            assert_eq!(run["failed_requests"], 9);
            let witness = support::invoke(
                SCENE,
                TRAFFIC,
                SLO,
                &["run", "--run-id", run["id"].as_str().unwrap()],
                1,
            );
            assert_eq!(witness["routes"]["shared.get"]["reasons"]["queue_full"], 9);
            assert_eq!(witness["failed_requests"], 9);
        }
    }
    assert_eq!((uniform, collision), (3, 1));
    let control = support::invoke(
        SCENE,
        &TRAFFIC.replace("workers: 1", "workers: 8"),
        SLO,
        &["run"],
        0,
    );
    assert_eq!(control["calibration"]["models"], evidence["models"]);
    assert_eq!(control["routes"]["shared.get"]["attempts"], 18);
    assert_eq!(
        control["calibration"]["classification"],
        "no_violation_observed"
    );
}
