//! Predictions from the receiver boundary and named prerequisite graph.
mod support;
use serde_json::json;
use support::invoke;
const EMPTY: &str = "invariants: []";
const SCENE: &str = "
actors:
  - id: api
    name: api
    workers: 400
    routes:
      - {id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 100, p100: 100}}
    connections:
      - target: data
        protocol: http1
        timeout_ms: 105
        pool: {size: 400}
  - id: data
    name: data
    workers: 400
    routes:
      - {id: read, endpoint_name: read, protocol: http1, latency_ms: {p0: 80, p100: 80}}";
const TRAFFIC: &str = "
scenarios:
  - name: live
    duration: 1100ms
    workload: [{id: arrivals, journey: api.get, rps: 1000, duration: 1s, timeout_ms: 110}]
    journeys: [{entry: api.get, calls: [{id: call, target: data.read}]}]";
const SLOWDOWN: &str = "
    events: [{at: 0ms, duration: 1100ms, target: data, extra_ms: 20}]";

#[test]
fn overlap_changes_the_witness() {
    let normal = invoke(SCENE, TRAFFIC, EMPTY, &["run"], 0);
    let fault = format!("{TRAFFIC}{SLOWDOWN}");
    let slow = invoke(SCENE, &fault, EMPTY, &["run"], 1);
    let e = &slow["calibration"];
    assert_eq!(normal["calibration"]["models"], e["models"]);
    assert_eq!(
        normal["calibration"]["classification"],
        "no_violation_observed"
    );
    assert_eq!(e["classification"], "conditional_vulnerability");
    assert_eq!(e["runs"].as_array().unwrap().len(), 3 * 3 * 8);
    assert_eq!(e["skipped_runs"], 0);
    for r in e["runs"].as_array().unwrap() {
        let timing = &e["models"][r["model"].as_u64().unwrap() as usize]["assumptions"];
        // Completion takes 100, 110 or 120ms. A response at 110 is late.
        if timing["dispatch_percent"] == 0 {
            assert_eq!(r["failed_requests"], 0)
        } else {
            assert_eq!(r["failed_requests"], r["requests"])
        }
    }
    let control = invoke(
        SCENE,
        &fault.replace("extra_ms: 20", "extra_ms: 9"),
        EMPTY,
        &["run"],
        0,
    );
    assert_eq!(
        control["calibration"]["classification"],
        "no_violation_observed"
    );
}

#[test]
fn dependency_transit_is_included_once() {
    let s = SCENE.replace("timeout_ms: 105", "timeout_ms: 105\n        network_ms: 7");
    let r = invoke(&s, TRAFFIC, EMPTY, &["run"], 0);
    assert_eq!(r["routes"]["api.get"]["p99_ms"], 100);
    assert_eq!(r["routes"]["data.read"]["p99_ms"], 87);
    let checks = &r["calibration"]["models"][0]["checks"];
    assert_eq!(checks["data.read"]["required_floor_ms"], 0);
    assert_eq!(checks["api.get"]["required_floor_ms"], 87);
}

#[test]
fn prerequisites_determine_the_minimum_response() {
    let scene = SCENE
        .replace("p0: 80, p100: 80", "p0: 55, p100: 55")
        .replace("timeout_ms: 105", "timeout_ms: 60");
    let parallel = TRAFFIC.replace("rps: 1000", "rps: 100").replace(
        "id: call, target: data.read}",
        "id: left, target: data.read}, {id: right, target: data.read}",
    );
    let r = invoke(&scene, &parallel, EMPTY, &["run"], 0);
    assert_eq!(
        r["calibration"]["models"][0]["checks"]["api.get"]["required_floor_ms"],
        55
    );
    let serial = parallel
        .replace("id: right,", "id: right, after: [left],")
        .replace("timeout_ms: 110", "timeout_ms: 130");
    let bad = invoke(&scene, &serial, EMPTY, &["run"], 3);
    assert_eq!(
        bad["calibration"]["classification"],
        "insufficient_evidence"
    );
    assert!(
        bad["calibration"]["rejected"]
            .to_string()
            .contains("mandatory dependencies")
    );
    assert_eq!(bad["calibration"]["runs"], json!([]));
    let ok = invoke(
        &scene.replace("p0: 100, p100: 100", "p0: 110, p100: 110"),
        &serial,
        EMPTY,
        &["run"],
        0,
    );
    assert_eq!(
        ok["calibration"]["models"][0]["checks"]["api.get"]["required_floor_ms"],
        110
    );
    assert_eq!(ok["routes"]["api.get"]["p99_ms"], 110);
}

#[test]
fn incompatible_measurements_cannot_pass_or_publish_a_recording() {
    let s = SCENE.replace("p0: 80, p100: 80", "p0: 101, p100: 101");
    let file = std::env::temp_dir().join(format!("unfit-{}.rlab", std::process::id()));
    let out = invoke(
        &s,
        TRAFFIC,
        EMPTY,
        &["run", "--record", file.to_str().unwrap()],
        3,
    );
    assert_eq!(out["calibration"]["selected_run"], json!(null));
    assert!(!file.exists());
    let configuration = invoke(&s, TRAFFIC, EMPTY, &["run", "--validate-only"], 0);
    assert!(configuration.get("calibration").is_none());
    invoke(
        SCENE,
        TRAFFIC,
        EMPTY,
        &["run", "--run-id", "not-a-recorded-run"],
        2,
    );
}

#[test]
fn obsolete_controls_and_latency_representations_are_rejected() {
    let old = [
        "100",
        "{histogram: [{count: 1, value: 100}]}",
        "{boundary: server, p50: 100}",
    ];
    for v in old {
        invoke(
            &SCENE.replace("{p0: 100, p100: 100}", v),
            TRAFFIC,
            EMPTY,
            &["run"],
            2,
        );
    }
    for key in ["local_work_ms", "processing_ms"] {
        invoke(
            &SCENE.replace("latency_ms", key),
            TRAFFIC,
            EMPTY,
            &["run"],
            2,
        );
    }
    invoke(
        SCENE,
        &format!("calibration: {{seeds: [0]}}\n{TRAFFIC}"),
        EMPTY,
        &["run"],
        2,
    );
    invoke(SCENE, TRAFFIC, EMPTY, &["run", "--trial", "0"], 2);
}

#[test]
fn unresolved_tail_is_not_evidence_of_safety() {
    let scene = SCENE.replace("p0: 100, p100: 100", "p50: 90, p99.99: 100");
    let r = invoke(&scene, TRAFFIC, EMPTY, &["run"], 3);
    assert!(
        r["insufficient"]
            .to_string()
            .contains("cannot resolve p99.99")
    );
    assert_eq!(r["calibration"]["runs"], json!([]));
}

#[test]
fn an_unobserved_objective_cannot_turn_into_success() {
    let rules = "invariants: [{name: reads, target: data.read, metric: latency, window: 2s, max: 70ms, percentile: 99, min_samples: 1000}]";
    let r = invoke(SCENE, TRAFFIC, rules, &["run"], 1);
    let key = "user.reads data.read";
    assert!(r["calibration"]["unknown_runs"][key].as_u64().unwrap() > 0);
    assert_eq!(
        r["calibration"]["by_invariant"][key],
        "insufficient_evidence"
    );
    assert!(r["violations"].get(key).is_some());
}

#[test]
fn nested_percentiles_with_no_maximum_still_check_a_fresh_execution() {
    let scene = SCENE
        .replace(
            "p0: 100, p100: 100",
            "p50: 10, p90: 15, p99: 50, p99.9: 100",
        )
        .replace("p0: 80, p100: 80", "p50: 3, p90: 5, p99: 25, p99.9: 60");
    let r = invoke(
        &scene,
        &TRAFFIC
            .replace(", timeout_ms: 110", "")
            .replace("rps: 1000", "rps: 1500"),
        EMPTY,
        &["run"],
        0,
    );
    // Two curves × three correlations × three dispatch schedules ×
    // three patterns. Two levels and four validations per hypothesis fit.
    assert_eq!(r["calibration"]["work"]["hypotheses"], 54);
    assert_eq!(r["calibration"]["untested_models"], 0);
    let models = r["calibration"]["models"].as_array().unwrap();
    assert!(
        models
            .iter()
            .any(|m| m["assumptions"]["correlation"] == "aligned")
    );
    for m in models {
        assert!(m["passes"].as_u64().unwrap() >= 3);
        assert!(m["checks"]["api.get"]["observations"].as_u64().unwrap() >= 1000);
        assert_eq!(m["checks"]["data.read"]["anchors"][2]["percentile"], "p99");
    }
}

#[test]
fn retry_boundaries_are_paired_and_excluded_from_representative_frequencies() {
    let original =
        std::env::temp_dir().join(format!("rlab-calibration-original-{}", std::process::id()));
    std::fs::write(&original, SCENE).unwrap();
    let scene = SCENE.replace(
        "timeout_ms: 105",
        "timeout_ms: 105\n        retry: {max_attempts: 2, initial_delay_ms: 5}",
    );
    let demand = TRAFFIC
        .replace("rps: 1000", "rps: 20")
        .replace("timeout_ms: 110", "timeout_ms: 220");
    let r = invoke(
        &scene,
        &demand,
        EMPTY,
        &["run", "--baseline-scene", original.to_str().unwrap()],
        0,
    );
    std::fs::remove_file(original).unwrap();
    let c = &r["calibration"];
    let targets: Vec<_> = c["runs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|v| v["targeted"] == true)
        .collect();
    assert_eq!(targets.len(), 3);
    for run in targets {
        assert_eq!(run["burst_gap_ms"], 110);
        assert_eq!(run["pattern"], "bursty");
        assert_eq!(run["new_failures"], 0);
        assert_eq!(run["recoveries"], 0);
    }
    let coverage = c["representative"].as_array().unwrap();
    assert_eq!(coverage.len(), 9);
    assert!(coverage.iter().all(|v| v["repetitions"] == 8));
    assert_eq!(
        c["work"]["reserved_starts"],
        c["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| 2 * r["requests"].as_u64().unwrap())
            .max()
            .unwrap()
    );
}

#[test]
fn a_zero_slack_fixed_star_has_only_one_dispatch_schedule() {
    let scene = SCENE.replace("p0: 80, p100: 80", "p0: 100, p100: 100");
    let r = invoke(&scene, TRAFFIC, EMPTY, &["run"], 0);
    let e = &r["calibration"];
    assert_eq!(e["models"].as_array().unwrap().len(), 1);
    assert_eq!(e["runs"].as_array().unwrap().len(), 24);
    assert_eq!(r["operations"], 2000);
    assert_eq!(r["occupancy_ms"], 200000);
    assert_eq!(r["operation_ms"], 200000);
    let explain = invoke(
        &scene,
        TRAFFIC,
        EMPTY,
        &["run", "--validate-only", "--explain"],
        0,
    );
    assert_eq!(explain["execution"]["summary"], "fanout");
}

#[test]
fn target_timings_change_only_with_the_edited_measurement() {
    let original = std::env::temp_dir().join(format!(
        "rlab-calibration-comparison-{}",
        std::process::id()
    ));
    std::fs::write(&original, SCENE).unwrap();
    let original_report = invoke(SCENE, TRAFFIC, EMPTY, &["run"], 0);
    let scene = SCENE.replace("p0: 80, p100: 80", "p0: 100, p100: 100");
    let changed = invoke(
        &scene,
        TRAFFIC,
        EMPTY,
        &["run", "--baseline-scene", original.to_str().unwrap()],
        1,
    );
    std::fs::remove_file(original).unwrap();
    let c = &changed["calibration"];
    assert_eq!(c["models"], original_report["calibration"]["models"]);
    let selected = &c["runs"][c["selected_run"].as_u64().unwrap() as usize];
    assert_eq!(selected["baseline_failed_requests"], 0);
    assert_eq!(selected["new_failures"], 1000);
    assert_eq!(selected["recoveries"], 0);
    assert_eq!(changed["failed_requests"], 1000);
}

#[test]
fn isolated_parent_still_contends_for_workers_with_its_own_copies() {
    let calls = TRAFFIC
        .replace("target: data.read", "target: data.read, count: 2")
        .replace("timeout_ms: 110", "timeout_ms: 700")
        .replace("rps: 1000", "rps: 5");
    let scene = SCENE
        .replace(
            "workers: 400\n    routes:\n      - {id: read",
            "workers: 1\n    queue: {capacity: 32}\n    routes:\n      - {id: read",
        )
        .replace("timeout_ms: 105", "timeout_ms: 500");
    let r = invoke(&scene, &calls, EMPTY, &["run"], 3);
    assert_eq!(r["calibration"]["runs"], json!([]));
    let ok = invoke(
        &scene.replace("workers: 1", "workers: 32"),
        &calls,
        EMPTY,
        &["run"],
        0,
    );
    assert_eq!(
        ok["calibration"]["models"][0]["checks"]["api.get"]["required_floor_ms"],
        80
    );
}

#[test]
fn another_scenario_cannot_bypass_a_required_join() {
    let impossible = SCENE.replace("p0: 100, p100: 100", "p0: 1, p100: 1");
    let other = format!(
        "{TRAFFIC}
  - name: unrelated
    duration: 1s
    workload: [{{id: a, journey: api.get, rps: 5}}, {{id: b, journey: data.read, rps: 5}}]"
    );
    let alone = invoke(&impossible, TRAFFIC, EMPTY, &["run"], 3);
    let joined = invoke(
        &impossible,
        &other,
        EMPTY,
        &["run", "--scenario", "live"],
        3,
    );
    assert_eq!(alone, joined);
}

#[test]
fn a_timer_that_was_never_exercised_is_an_evidence_gap() {
    let calls = TRAFFIC
        .replace("target: data.read", "target: data.read, probability_ppm: 1")
        .replace("rps: 1000", "rps: 5");
    let r = invoke(SCENE, &calls, EMPTY, &["run"], 3);
    let e = &r["calibration"];
    let key = "latency_below_timeout data.read";
    assert_eq!(e["unknown_runs"][key], 72);
    assert_eq!(e["classification"], "insufficient_evidence");
    assert_eq!(e["by_invariant"][key], "insufficient_evidence");
    assert!(r["insufficient"].to_string().contains(key));
}

#[test]
fn separate_declarations_need_the_same_worker_and_lease_waves_as_copies() {
    // At most two 8ms calls can proceed. Even a single request needs
    // a second wave before it can finish waiting for its third reply.
    for (workers, pool) in [(2, 32), (32, 2)] {
        let scene = SCENE
            .replace("p0: 100, p100: 100","p0: 12, p100: 12")
            .replace("p0: 80, p100: 80","p0: 8, p100: 8")
            .replace("timeout_ms: 105","timeout_ms: 500")
            .replace("size: 400", &format!("size: {pool}, queue_capacity: 32"))
            .replace("workers: 400\n    routes:\n      - {id: read",
                &format!("workers: {workers}\n    queue: {{capacity: 32}}\n    routes:\n      - {{id: read"));
        for steps in [
            "{id: call, target: data.read, count: 3}",
            "{id: a, target: data.read}, {id: b, target: data.read}, {id: c, target: data.read}",
        ] {
            let traffic = TRAFFIC
                .replace("{id: call, target: data.read}", steps)
                .replace("rps: 1000, duration: 1s, timeout_ms: 110", "rps: 5")
                .replace("1100ms", "2s");
            let r = invoke(&scene, &traffic, EMPTY, &["run"], 3);
            assert!(
                r["calibration"]["rejected"][0]["reason"]
                    .as_str()
                    .unwrap()
                    .contains("at least 16ms")
            );
            let ok = invoke(
                &scene.replace("p0: 12, p100: 12", "p0: 16, p100: 16"),
                &traffic,
                EMPTY,
                &["run"],
                if pool == 2 { 1 } else { 0 },
            );
            assert_eq!(
                ok["calibration"]["models"][0]["checks"]["api.get"]["required_floor_ms"],
                16
            );
            assert_eq!(ok["routes"]["api.get"]["p99_ms"], 16);
        }
    }
}

#[test]
fn mandatory_waves_respect_prerequisites_and_successors_on_the_same_resource() {
    // The short call runs outside both read waves in either direction.
    // One open requires 2 + ceil(3 / 2) * 10 = 22 ms. Three opens
    // also take two waves, raising the minimum to 4 + 20 = 24 ms.
    for (workers, leases) in [(2, 64), (64, 2)] {
        let scene = format!(
            "
actors:
  - id: api
    name: api
    workers: 32
    routes:
      - {{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 20, p100: 20}}}}
    connections:
      - target: data
        protocol: http1
        timeout_ms: 1000
        pool: {{size: {leases}, queue_capacity: 1000}}
  - id: data
    name: data
    workers: {workers}
    queue: {{capacity: 1000}}
    routes:
      - {{id: open, endpoint_name: open, protocol: http1, latency_ms: {{p0: 2, p100: 2}}}}
      - {{id: read, endpoint_name: read, protocol: http1, latency_ms: {{p0: 10, p100: 10}}}}"
        );
        for (minimum, steps) in [
            (
                22,
                "{id: open, target: data.open},
                  {id: a, target: data.read, count: 3, after: [open]}",
            ),
            (
                22,
                "{id: open, target: data.open},
                  {id: a, target: data.read, after: [open]},
                  {id: b, target: data.read, after: [open]},
                  {id: c, target: data.read, after: [open]}",
            ),
            (
                22,
                "{id: a, target: data.read, count: 3},
                  {id: close, target: data.open, after: [a]}",
            ),
            (
                22,
                "{id: a, target: data.read},
                  {id: b, target: data.read},
                  {id: c, target: data.read},
                  {id: close, target: data.open, after: [a, b, c]}",
            ),
            (
                24,
                "{id: open, target: data.open, count: 3},
                  {id: a, target: data.read, count: 3, after: [open]}",
            ),
            (
                24,
                "{id: x, target: data.open},
                  {id: y, target: data.open},
                  {id: z, target: data.open},
                  {id: a, target: data.read, after: [x,y,z]},
                  {id: b, target: data.read, after: [x,y,z]},
                  {id: c, target: data.read, after: [x,y,z]}",
            ),
        ] {
            let traffic = TRAFFIC
                .replace("{id: call, target: data.read}", steps)
                .replace("rps: 1000, duration: 1s, timeout_ms: 110", "rps: 1")
                .replace("1100ms", "10s");
            let rejected = invoke(&scene, &traffic, EMPTY, &["run"], 3);
            assert!(
                rejected["calibration"]["rejected"][0]["reason"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("at least {minimum}ms"))
            );
            let feasible = invoke(
                &scene.replace(
                    "p0: 20, p100: 20",
                    &format!("p0: {minimum}, p100: {minimum}"),
                ),
                &traffic,
                EMPTY,
                &["run"],
                if leases == 2 { 1 } else { 0 },
            );
            let models = feasible["calibration"]["models"].as_array().unwrap();
            assert_eq!(models.len(), 1);
            assert_eq!(models[0]["checks"]["api.get"]["required_floor_ms"], minimum);
            assert_eq!(feasible["routes"]["api.get"]["p99_ms"], minimum);
        }
    }
}

#[test]
fn separate_variable_siblings_still_exercise_aligned_and_staggered_ranks() {
    let scene = SCENE
        .replace("workers: 400", "workers: 32")
        .replace("size: 400", "size: 16")
        .replace("p0: 100, p100: 100", "p0: 10, p100: 10")
        .replace("p0: 80, p100: 80", "p0: 1, p100: 8")
        .replace("timeout_ms: 105", "timeout_ms: 100");
    let rule = "invariants: [{name: quick, target: api.get, metric: latency, window: 1s, max: 10ms, percentile: 50}]";
    for steps in [
        "{id: fetch, target: data.read, count: 2}",
        "{id: fetch, target: data.read}, {id: fetch2, target: data.read}",
    ] {
        let traffic = TRAFFIC
            .replace("1100ms", "1s")
            .replace("arrivals", "b")
            .replace("rps: 1000", "rps: 100")
            .replace("timeout_ms: 110", "timeout_ms: 200")
            .replace("{id: call, target: data.read}", steps)
            + "\n    events: [{at: 0ms, duration: 1s, target: data, extra_ms: 3.25}]";
        let r = invoke(&scene, &traffic, rule, &["run"], 1);
        let study = &r["calibration"];
        assert_eq!(study["work"]["hypotheses"], 54);
        let failures = study["runs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|run| run["violations"]["user.quick api.get"].is_object())
            .collect::<Vec<_>>();
        assert_eq!(failures.len(), 96);
        for kind in ["aligned", "staggered"] {
            let count = failures
                .iter()
                .filter(|run| {
                    let i = run["model"].as_u64().unwrap() as usize;
                    study["models"][i]["assumptions"]["correlation"] == kind
                })
                .count();
            assert_eq!(count, 48);
        }
    }
}
