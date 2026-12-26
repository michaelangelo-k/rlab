//! Independent, closed-form predictions through the same CLI an agent uses.
use serde_json::{Value, json};
use std::{fs, process::Command};

mod support;
use support::invoke;
const SCENE: &str = include_str!("../examples/calibration/scene.yaml");
const SCENARIOS: &str = include_str!("../examples/calibration/scenarios.yaml");
const EMPTY: &str = "invariants: []";
const STEADY: &[&str] = &["run", "--scenario", "steady"];
const SLOW: &[&str] = &["run", "--scenario", "slowdown"];

#[test]
fn overlap_changes_the_witness() {
    let rules = include_str!("../examples/calibration/invariants.yaml");
    let a = invoke(SCENE, SCENARIOS, rules, STEADY, 0);
    let b = invoke(SCENE, SCENARIOS, rules, SLOW, 1);
    assert_eq!(a["calibration"]["classification"], "no_violation_observed");
    let result = &b["calibration"];
    assert_eq!(a["calibration"]["models"], result["models"]);
    assert_eq!(a["routes"]["api.get"]["p99_ms"], 100);
    assert_eq!(result["classification"], "conditional_vulnerability");
    assert_eq!(
        result["by_invariant"]["latency_below_timeout api.get"],
        "conditional_vulnerability"
    );
    for (i, t) in result["trials"].as_array().unwrap().iter().enumerate() {
        assert_eq!(t["seed"], [23, 71][i % 2]);
        assert_eq!(t["baseline_failed_requests"], 0);
        // Floor(20 * 45 / 100) + 100 = 109. Exactly 110 expires.
        assert_eq!(t["failed_requests"], if i < 4 { 0 } else { 1000 });
        if i >= 4 {
            assert_eq!(
                t["violations"]["latency_below_timeout api.get"]["first_ms"],
                110
            );
            assert_eq!(t["introduced"], json!(["latency_below_timeout api.get"]));
        }
    }
    assert_eq!(result["trials"].as_array().unwrap().len(), 8);
    assert_eq!(b["failed_requests"], 1000);
    let mut args = SLOW.to_vec();
    args.extend(["--executor", "reference"]);
    assert_eq!(invoke(SCENE, SCENARIOS, rules, &args, 1), b);
    assert_eq!(b["operation_ms"], b["occupancy_ms"]);
}

#[test]
fn incompatible_baseline_cannot_pass() {
    let s = SCENE.replace("latency_ms: 100", "latency_ms: 79");
    let r = invoke(&s, SCENARIOS, EMPTY, SLOW, 3);
    assert_eq!(r["requests"], 0);
    assert!(
        r["calibration"]["rejected"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("80ms")
    );
    assert_eq!(r["calibration"]["trials"], json!([]));
    let out = invoke(&s, SCENARIOS, EMPTY, &["run", "--validate-only"], 0);
    assert!(out.get("calibration").is_none());
    let timeout = SCENARIOS.replace(", deadline_ms: 110", "");
    assert!(
        invoke(SCENE, &timeout, EMPTY, STEADY, 2)
            .to_string()
            .contains("deadline_ms")
    );
    for field in [", local_work_ms: 33", ", latency_unknown: 7"] {
        invoke(
            &SCENE.replace("latency_ms: 100", &format!("latency_ms: 100{field}")),
            SCENARIOS,
            EMPTY,
            STEADY,
            2,
        );
    }
    let no_file = std::env::temp_dir().join(format!("unfit-{}.rlab", std::process::id()));
    invoke(
        &s,
        SCENARIOS,
        EMPTY,
        &[
            "run",
            "--scenario",
            "steady",
            "--record",
            no_file.to_str().unwrap(),
        ],
        3,
    );
    assert!(!no_file.exists());
}

#[test]
fn ordering_changes_the_critical_path() {
    let scene = SCENE
        .replace("latency_ms: 80", "latency_ms: 55")
        .replace("timeout_ms: 105", "timeout_ms: 60");
    let graph = SCENARIOS.replace(
        "calls: [{target: data.read}]",
        "calls: [{target: data.read, id: x}, {target: data.read}]",
    );
    let ok = invoke(&scene, &graph, EMPTY, STEADY, 0);
    assert_eq!(
        ok["calibration"]["models"][0]["checks"]["api.get"]["required_floor_ms"],
        55
    );
    // 55 + 55 exceeds 100. A 115ms deadline lets us observe the full 110ms path. Static reservations total 120ms.
    let serial = graph.replace(
        "id: x}, {target: data.read}",
        "id: x}, {target: data.read, after: [x]}",
    );
    let serial = serial.replace("deadline_ms: 110", "deadline_ms: 115");
    let failed = invoke(&scene, &serial, EMPTY, STEADY, 1);
    assert_eq!(
        failed["calibration"]["classification"],
        "insufficient_evidence"
    );
    assert!(
        failed["calibration"]["rejected"]
            .to_string()
            .contains("110ms")
    );
    assert!(!failed["violations"].as_object().unwrap().is_empty());
}

#[test]
fn extra_processing_delays_a_sequential_dispatch() {
    for change in ["extra_ms: 20", "latency_multiplier: 2"] {
        let w = SCENARIOS.replace("[0, 45, 50, 100]", "[100]").replace(
            "target: data, extra_ms: 20",
            &format!("target: api, {change}"),
        );
        let r = invoke(SCENE, &w, EMPTY, SLOW, 1);
        assert_eq!(r["failed_requests"], 1000);
        assert_eq!(r["calibration"]["classification"], "consistent_failure");
    }
}

#[test]
fn server_and_client_do_not_double_count_transit() {
    let s = SCENE.replace("timeout_ms: 105", "timeout_ms: 105\n        network_ms: 7");
    for (boundary, cost, wait) in [("server", 87, 0), ("handler", 87, 0), ("client", 80, 7)] {
        let scene = s.replace(
            "latency_ms: 80",
            &format!("latency_ms: {{boundary: {boundary}, histogram: [{{value: 80, count: 10}}]}}"),
        );
        let r = invoke(&scene, SCENARIOS, EMPTY, STEADY, 0);
        assert_eq!(r["routes"]["data.read"]["p99_ms"], cost);
        assert_eq!(
            r["calibration"]["models"][0]["checks"]["data.read"]["required_floor_ms"],
            wait
        );
        assert_eq!(r["routes"]["api.get"]["p99_ms"], 100);
    }
}

#[test]
fn exact_histogram_and_sparse_tail_survive_rank_pairing() {
    let w = SCENARIOS
        .replace("[0, 45, 50, 100]", "[100]")
        .replace("name: steady", "name: steady\n    seed: 1");
    let h = "{histogram: [{value: 90, count: 5}, {value: 100, count: 5}]}";
    for (profile, curves) in [(h, 1), ("{p50: 90, p90: 97, p99: 104}", 2)] {
        let scene = SCENE.replace("latency_ms: 100", &format!("latency_ms: {profile}"));
        let r = invoke(&scene, &w, EMPTY, STEADY, 0);
        let models = r["calibration"]["models"].as_array().unwrap();
        assert_eq!(models.len(), curves);
        for m in models {
            assert_eq!(m["checks"]["api.get"]["max_paired_error_ms"], 0);
            assert_eq!(m["checks"]["api.get"]["required_floor_ms"], 80);
        }
    }
}

#[test]
fn unresolved_tail_is_not_evidence_of_safety() {
    let profile = SCENE.replace("latency_ms: 100", "latency_ms: {p50: 90, p99.99: 100}");
    let out = invoke(&profile, SCENARIOS, EMPTY, STEADY, 3);
    assert!(
        out["insufficient"]
            .to_string()
            .contains("cannot resolve rank")
    );
}

#[test]
fn expiry_is_a_censored_measurement_and_a_runtime_failure() {
    let scene = "actors: [{type: service, name: api, workers: 300, routes: [{endpoint_name: get, protocol: http1, latency_ms: {p50: 20, p99: 99}}]}]";
    let traffic = "scenarios: [{name: steady, duration: 10s, workload: [{journey: api.get, rps: 1000, deadline_ms: 100}]}]";
    let r = invoke(scene, traffic, EMPTY, STEADY, 1);
    assert_eq!(r["calibration"]["models"].as_array().unwrap().len(), 2);
    let check = &r["calibration"]["models"][0]["checks"]["api.get"];
    assert_eq!(check["timeout_bounds_ppm"], json!([0, 10000]));
    assert_eq!(check["censored"], r["failed_requests"]);
    assert!(r["failed_requests"].as_u64().unwrap() > 0);
}

#[test]
fn incomplete_trial_is_visible_even_if_another_trial_passes() {
    let checks = "invariants: [{name: reads, target: data.read, metric: latency, window: 1s, max: 100ms, percentile: 99, min_samples: 990}]";
    let r = invoke(SCENE, SCENARIOS, checks, STEADY, 3);
    assert!(!r["insufficient"].as_array().unwrap().is_empty());
    assert_eq!(r["calibration"]["classification"], "insufficient_evidence");
}

#[test]
fn deployment_and_timeout_changes_never_recalibrate_candidate() {
    let baseline = "examples/calibration/scene.yaml";
    let s = SCENE.replace("105", "61");
    let r = invoke(
        &s,
        SCENARIOS,
        EMPTY,
        &["run", "--scenario", "steady", "--baseline-scene", baseline],
        1,
    );
    assert_eq!(
        r["calibration"]["models"][0]["checks"]["data.read"]["timeout_ms"],
        105
    );
    assert_eq!(r["failed_requests"], 1000);
    assert_eq!(r["calibration"]["trials"][0]["baseline_failed_requests"], 0);
    let s = SCENE.replace(
        "workers: 240",
        "replicas: {min: 1, max: 3}\n    workers: 240",
    );
    let grid = support::invoke_all(
        &s,
        SCENARIOS,
        EMPTY,
        &["explore", "--scenario", "steady"],
        0,
    );
    let points = grid["configurations"].as_array().unwrap();
    assert_eq!(points.len(), 3);
    for p in points {
        assert_eq!(
            points[0]["reports"][0]["calibration"]["models"],
            p["reports"][0]["calibration"]["models"]
        );
    }
}

#[test]
fn calibrated_checkpoint_matches_direct() {
    let dir = std::env::temp_dir().join(format!("rlab-calibration-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("capture.rlab");
    let run = |cmd: &str, args: &[&str], code: i32| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rlab"));
        c.arg(cmd);
        if matches!(cmd, "run" | "replay") {
            c.args([
                "examples/calibration/scene.yaml",
                "examples/calibration/scenarios.yaml",
                "examples/calibration/invariants.yaml",
                "--scenario",
                "slowdown",
            ]);
        } else {
            c.arg(&path);
        }
        let out = c.args(args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        out.stdout
    };
    let a = run("run", &["--json"], 1);
    let b = run(
        "run",
        &[
            "--record",
            path.to_str().unwrap(),
            "--checkpoint",
            "50ms",
            "--json",
        ],
        1,
    );
    assert!(a == b && b == run("report", &["--json"], 0));
    for tick in [0, 9, 10, 49, 50, 51, 109, 110, 111, 1000, 1099, 1109] {
        let at = format!("{tick}ms");
        for fmt in ["--yaml", "--json"] {
            let direct = run("replay", &["--at", &at, fmt], 0);
            let restored = run("inspect", &["--at", &at, fmt], 0);
            assert!(direct == restored, "{at} {fmt}");
        }
    }
    let graph: Value = serde_json::from_slice(&run(
        "series",
        &["--metric", "route.latency_ms", "--json"],
        0,
    ))
    .unwrap();
    assert!(!graph["points"].as_array().unwrap().is_empty());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn simultaneous_pairs_identify_queue_time() {
    let scene="actors:
  - type: service
    name: api
    workers: 1
    queue: {capacity: 2}
    routes: [{endpoint_name: get, protocol: http1, latency_ms: {histogram: [{value: 5, count: 500}, {value: 10, count: 500}]}}]";
    let traffic = "scenarios:
  - name: steady
    duration: 10s
    workload:
      - {journey: api.get, rps: 50, deadline_ms: 30}
      - {journey: api.get, rps: 50, deadline_ms: 30}";
    let r = invoke(scene, traffic, EMPTY, STEADY, 0);
    assert_eq!(
        r["calibration"]["models"][0]["checks"]["api.get"]["queue_work_ms"],
        5
    );
    assert_eq!(r["operation_ms"], 500 * (5 + 10));
    assert_eq!(r["routes"]["api.get"]["p99_ms"], 10);
}

#[test]
fn extending_a_timeout_cannot_prove_recovery_from_censored_data() {
    let scene = "actors: [{type: service, name: api, workers: 200, routes: [{endpoint_name: get, protocol: http1, latency_ms: 100}]}]";
    let traffic = "calibration: {baseline: steady}
scenarios:
  - {name: steady, duration: 1s, workload: [{journey: api.get, rps: 100, deadline_ms: 100}]}
  - {name: change, duration: 1s, workload: [{journey: api.get, rps: 100, deadline_ms: 150}]}";
    let r = invoke(scene, traffic, EMPTY, &["run", "--scenario", "change"], 3);
    let t = &r["calibration"]["trials"][0];
    assert_eq!(t["baseline_failed_requests"], 100);
    assert_eq!(t["resolved"], json!([]));
    assert!(r["insufficient"].to_string().contains("uncensored"));
}

#[test]
fn no_samples_do_not_count_as_a_passing_trial() {
    let rules = "invariants: [{name: reads, target: data.read, metric: latency, window: 1s, max: 70ms, percentile: 99, min_samples: 995}]";
    let r = invoke(SCENE, SCENARIOS, rules, STEADY, 1);
    let key = "user.reads data.read";
    assert_eq!(
        r["calibration"]["by_invariant"][key],
        "insufficient_evidence"
    );
    assert_eq!(r["calibration"]["unknown_trials"][key], 6);
    assert!(r["violations"].get(key).is_some());
}

#[test]
fn candidate_outage_is_only_validated_against_candidate_capacity() {
    let scene = SCENE.replace(
        "workers: 200",
        "workers: 200\n    replicas: {min: 1, max: 3}",
    );
    let w = SCENARIOS.replace("extra_ms: 20", "unavailable_replicas: 2");
    let r = invoke(
        &scene,
        &w,
        EMPTY,
        &["run", "--scenario", "slowdown", "--replicas", "data=3"],
        0,
    );
    assert_eq!(r["failed_requests"], 0);
    invoke(
        &scene,
        &w,
        EMPTY,
        &["run", "--scenario", "slowdown", "--replicas", "data=1"],
        2,
    );
}

#[test]
fn invalid_options_precede_fitting_and_trial_replay_selects_the_witness() {
    let bad = SCENE.replace("latency_ms: 100", "latency_ms: 79");
    for extra in [
        vec!["--executor", "fanout"],
        vec!["--record", "examples/calibration/scene.yaml"],
        vec!["--record", "unused.rlab", "--checkpoint", "0ms"],
    ] {
        let mut args = SLOW.to_vec();
        args.extend(extra);
        invoke(&bad, SCENARIOS, EMPTY, &args, 2);
    }
    for (trial, failures) in [("0", 0), ("4", 1)] {
        let r = invoke(
            SCENE,
            SCENARIOS,
            EMPTY,
            &[
                "replay",
                "--scenario",
                "slowdown",
                "--at",
                "110ms",
                "--trial",
                trial,
            ],
            0,
        );
        assert_eq!(r["failed_requests"], failures);
    }
    invoke(
        SCENE,
        SCENARIOS,
        EMPTY,
        &[
            "replay",
            "--scenario",
            "slowdown",
            "--at",
            "110ms",
            "--trial",
            "8",
        ],
        2,
    );
}

#[test]
fn comparing_recordings_keeps_missing_samples_out_of_resolutions() {
    let dir = std::env::temp_dir().join(format!("rlab-compare-fit-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let a = dir.join("a.rlab");
    let b = dir.join("b.rlab");
    let rules = "invariants: [{name: reads, target: api.get, metric: latency, window: 2s, max: 90ms, percentile: 99, min_samples: 10}]";
    for (scene, path) in [
        (SCENE.to_owned(), &a),
        (SCENE.replace("timeout_ms: 105", "timeout_ms: 61"), &b),
    ] {
        invoke(
            &scene,
            SCENARIOS,
            rules,
            &[
                "run",
                "--scenario",
                "steady",
                "--baseline-scene",
                "examples/calibration/scene.yaml",
                "--record",
                path.to_str().unwrap(),
            ],
            1,
        );
    }
    let out = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .arg("compare")
        .arg(&a)
        .arg(&b)
        .arg("--json")
        .output()
        .unwrap();
    assert!(out.status.success());
    let diff: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(diff["same_fit"], true);
    assert_eq!(diff["resolved"], json!([]));
    assert!(
        diff["insufficient"]["after"]
            .to_string()
            .contains("0 eligible")
    );
    assert!(
        diff["introduced"]
            .to_string()
            .contains("latency_below_timeout")
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn paired_ranks_expose_different_blast_radii_for_identical_marginals() {
    let scene = SCENE
        .replace("latency_ms: 100", "local_work_ms: 0")
        .replace(
            "latency_ms: 80",
            "latency_ms: {histogram: [{value: 5, count: 1}, {value: 60, count: 1}]}",
        )
        .replace("size: 200", "size: 400")
        .replace("workers: 200", "workers: 400");
    let traffic = SCENARIOS
        .replace(
            "lead_percent: [0, 45, 50, 100]",
            "correlation: [independent, aligned, staggered]",
        )
        .replace("target: data.read", "target: data.read, count: 2")
        .replace("extra_ms: 20", "extra_ms: 45");
    let r = invoke(&scene, &traffic, EMPTY, SLOW, 1);
    let trials = r["calibration"]["trials"].as_array().unwrap();
    assert_eq!(trials.len(), 6);
    // Each slow reply reaches exactly 105ms. With half-space rotation,
    // exactly one of two siblings is slow. Aligned siblings fail together.
    for seed in 0..2 {
        let n = |model: usize| {
            trials[2 * model + seed]["failed_requests"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(n(2), 1000);
        assert!((440..=560).contains(&n(1)));
        assert!((690..=810).contains(&n(0)));
        assert!(trials.iter().all(|t| t["baseline_failed_requests"] == 0));
    }
}

#[test]
fn nested_percentiles_can_fit_without_a_maximum_or_an_exclusive_time() {
    let scene = SCENE
        .replace(
            "latency_ms: 100",
            "latency_ms: {p50: 10, p90: 15, p99: 50, p99.9: 100}",
        )
        .replace(
            "latency_ms: 80",
            "latency_ms: {p50: 3, p90: 5, p99: 25, p99.9: 60}",
        )
        .replace("timeout_ms: 105", "timeout_ms: 80");
    let traffic = SCENARIOS
        .replace("deadline_ms: 110", "deadline_ms: 150")
        .replace("lead_percent: [0, 45, 50, 100]", "lead_percent: [0, 100]");
    let r = invoke(&scene, &traffic, EMPTY, STEADY, 0);
    let e = &r["calibration"];
    assert!(
        e["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["assumptions"]["correlation"] == "aligned")
    );
    assert!(
        e["rejected"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["assumptions"]["correlation"] == "independent")
    );
    assert_eq!(e["models"][0]["checks"]["api.get"]["timeout_ms"], 150);
    assert_eq!(e["models"][0]["checks"]["data.read"]["timeout_ms"], 80);
}
