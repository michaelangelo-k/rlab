//! Two routes can have identical inclusive measurements and different
//! dispatch times. The difference matters when both need the same worker.
mod support;

#[test]
fn zero_duration_dependency_still_obeys_sequential_dispatch() {
    let traffic = "
calibration: {lead_percent: [100]}
scenarios:
  - name: slowdown
    duration: 1s
    workload: [{journey: api.get, rps: 1000, deadline_ms: 110}]
    journeys: [{entry: api.get, calls: [{target: data.read}]}]
    events: [{at: 0ms, duration: 1s, target: data, extra_ms: 20}]";
    for (duration, failures) in [(0, 900), (1, 901)] {
        let scene = include_str!("../examples/calibration/scene.yaml")
            .replace("latency_ms: 80", &format!("latency_ms: {duration}"));
        let report = support::invoke(
            &scene,
            traffic,
            "invariants: []",
            &["run", "--scenario", "slowdown"],
            1,
        );
        // The parent dispatches at 100 - duration. Only calls admitted
        // before tick 1000 incur the extra 20ms and miss the 110ms deadline.
        assert_eq!(report["requests"], 1000);
        assert_eq!(report["failed_requests"], failures);
        assert_eq!(report["routes"]["api.get"]["reasons"]["deadline"], failures);
        assert_eq!(report["routes"]["data.read"]["attempts"], 1000);
    }
}

const SCENE: &str = "
actors:
  - type: service
    name: root
    workers: 10
    routes: [{endpoint_name: get, protocol: http1, local_work_ms: 0}]
    connections:
      - {target: left, protocol: http1, timeout_ms: 300, pool: {size: 10}}
      - {target: gate, protocol: http1, timeout_ms: 300, pool: {size: 10}}
      - {target: right, protocol: http1, timeout_ms: 300, pool: {size: 10}}
  - type: service
    name: gate
    workers: 10
    routes: [{endpoint_name: get, protocol: http1, local_work_ms: 70}]
  - type: service
    name: left
    workers: 10
    routes: [{endpoint_name: get, protocol: http1, latency_ms: 100}]
    connections:
      - {target: shared, protocol: http1, timeout_ms: 150, pool: {size: 10}}
  - type: service
    name: right
    workers: 10
    routes: [{endpoint_name: get, protocol: http1, latency_ms: 100}]
    connections:
      - {target: shared, protocol: http1, timeout_ms: 150, pool: {size: 10}}
  - type: service
    name: shared
    workers: 2
    routes: [{endpoint_name: get, protocol: http1, latency_ms: 30}]";

const TRAFFIC: &str = "
scenarios:
  - name: capacity_cut
    duration: 5s
    workload: [{journey: root.get, rps: 2, duration: 4500ms, deadline_ms: 700}]
    journeys:
      - entry: root.get
        calls:
          - {target: left.get}
          - {target: gate.get, id: gate}
          - {target: right.get, after: [gate]}
      - entry: left.get
        calls: [{target: shared.get}]
      - entry: right.get
        calls: [{target: shared.get}]
    events: [{at: 0ms, duration: 5s, target: shared, workers: 1}]";

const SLO: &str = "
invariants:
  - {name: availability, target: root.get, metric: success_rate, window: 5s, min: 100%}";

#[test]
fn additional_seeds_cannot_silently_hide_the_collision() {
    // The 64-trial limit covers three uniform schedules at 21 seeds,
    // with no room to cover either mixed schedule at all 21 seeds.
    let seeds: Vec<_> = (0..21).collect();
    let traffic = format!("calibration: {{seeds: {seeds:?}}}\n{TRAFFIC}");
    let report = support::invoke(SCENE, &traffic, SLO, &["run"], 3);
    let evidence = &report["calibration"];
    assert_eq!(evidence["trials"].as_array().unwrap().len(), 63);
    assert_eq!(evidence["untested_models"], 2);
    assert_eq!(evidence["classification"], "insufficient_evidence");
    assert!(!report["insufficient"].as_array().unwrap().is_empty());
}

#[test]
fn mixed_dispatch_times_expose_a_shared_worker_collision() {
    // At 2 RPS, successive roots are 500ms apart. Within each root a
    // uniform lead leaves 70ms between the starts of the two 30ms calls.
    // With only left sequential, it works for 100 - 30 = 70ms before
    // dispatch. Right finishes waiting for the gate at that exact tick.
    let report = support::invoke(SCENE, TRAFFIC, SLO, &["run"], 1);
    let evidence = &report["calibration"];
    assert_eq!(evidence["classification"], "conditional_vulnerability");
    assert_eq!(report["requests"], 9);
    assert_eq!(report["failed_requests"], 9);
    assert_eq!(report["routes"]["shared.get"]["reasons"]["queue_full"], 9);
    let mut saw_uniform = false;
    let mut saw_collision = false;
    for trial in evidence["trials"].as_array().unwrap() {
        let model = &evidence["models"][trial["model"].as_u64().unwrap() as usize];
        let timing = &model["assumptions"];
        assert_eq!(trial["baseline_failed_requests"], 0);
        if timing["sequential_route"].is_null() {
            saw_uniform = true;
            assert_eq!(trial["failed_requests"], 0);
        } else if timing["sequential_route"] == "left.get" && timing["lead_percent"] == 0 {
            saw_collision = true;
            assert_eq!(trial["failed_requests"], 9);
            assert_eq!(trial["introduced"][0], "user.availability root.get");
        }
    }
    assert!(saw_uniform && saw_collision);

    // One additional worker admits both calls even when the starts coincide.
    let restored = TRAFFIC.replace("workers: 1", "workers: 2");
    let control = support::invoke(SCENE, &restored, SLO, &["run"], 0);
    assert_eq!(control["calibration"]["models"], evidence["models"]);
    assert_eq!(control["routes"]["shared.get"]["attempts"], 18);
    assert_eq!(control["failed_requests"], 0);
    assert_eq!(
        control["calibration"]["classification"],
        "no_violation_observed"
    );
}
