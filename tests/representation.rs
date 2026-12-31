mod support;
use serde_json::Value;
use support::{invoke, invoke_all};

const SCENE:&str="
actors:
 - id: app
   name: app
   workers: 4
   replicas: 1
   max_connections: 4
   routes:
    - {id: s, endpoint_name: get_ps, protocol: http1, latency_ms: {p0: 0.000000002, p100: 0.000000002}}
   operations:
    - {id: q, operation_name: query, protocol: postgres_simple, latency_ms: {p0: 0.000000001, p100: 0.000000001}}
   connections:
    - {target: app, protocol: postgres_simple, pool: {size: 2}, timeout_ms: 10, network_ms: 0.000000001}
";
const TRAFFIC: &str = "scenarios:
 - name: one
   duration: 100ms
   workload: [{id: source, journey: app.get_ps, rps: 1000}]
   journeys: [{entry: app.get_ps, calls: [{id: query, target: app.query}]}]";
const RULES: &str = "invariants: []";
#[test]
fn shared_axis_and_decimal_lexemes_survive_a_sweep() {
    let direct = invoke(SCENE, TRAFFIC, RULES, &["run"], 0);
    assert_eq!(
        direct["routes"]["app.get_ps"]["p99_ms"].as_f64(),
        Some(2e-9)
    );
    let range = SCENE.replace("replicas: 1", "replicas: {min: 1, max: 3}");
    let grid = invoke_all(&range, TRAFFIC, RULES, &["explore"], 0);
    assert_eq!(grid["passed"], 3);
    assert_eq!(grid["configurations"][0]["reports"][0], direct);
    assert_eq!(grid["worst_case_configuration"]["one"]["occurrences"], 0);
    let excess = range.replace("size: 2", "size: 5");
    let plan = invoke_all(&excess, TRAFFIC, RULES, &["plan"], 0);
    assert_eq!(plan["capacity"]["app"]["worst_case"]["headroom"], -3);
}
#[test]
fn output_precisely_distinguishes_one_picosecond_after_three_hours() {
    let scope = TRAFFIC
        .replace("100ms", "4h")
        .replace("rps: 1000", "rps: 1000, start: 3h, duration: 1ms");
    let policy =
        "invariants: [{name: auth, target: app.get_ps, metric: failures, max: 0, window: 4h}]";
    let r = invoke(SCENE, &scope, policy, &["run"], 3);
    assert_eq!(r["tick_ms"].to_string(), "14399999.999999999");
    assert!(
        r["calibration"]["unknown_runs"]["user.auth app.get_ps"]
            .as_u64()
            .unwrap()
            > 0
    );
    let file = std::env::temp_dir().join(format!("rlab-display-{}.rlab", std::process::id()));
    let path = file.to_str().unwrap();
    invoke(
        SCENE,
        &scope,
        policy,
        &[
            "run",
            "--record",
            path,
            "--checkpoint",
            "1h",
            "--bucket",
            "1h",
        ],
        3,
    );
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_rlab"))
        .args(["events", path, "--target", "app.get_ps", "--json"])
        .output()
        .unwrap();
    std::fs::remove_file(file).unwrap();
    let events: Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = events["events"].as_array().unwrap();
    assert_eq!(rows[0]["tick_ms"], 10800000);
    assert_eq!(
        rows.last().unwrap()["tick_ms"].to_string(),
        "10800000.000000002"
    );
}

#[test]
fn objective_names_do_not_change_units_or_decimal_evidence() {
    let objective = |p: &str| {
        format!(
            "invariants: [{{name: reasons, target: app.get_ps, metric: latency, percentile: {p}, max: 1ms, window: 100ms}}]"
        )
    };
    let r = invoke(SCENE, TRAFFIC, &objective("0.0000000001"), &["run"], 0);
    let evidence = r["objectives"].to_string();
    assert!(
        evidence.contains("start_ms") && !evidence.contains("start_ps"),
        "{evidence}"
    );
    invoke(
        SCENE,
        TRAFFIC,
        &objective("100.00000000000000001"),
        &["run"],
        2,
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_rlab"))
        .current_dir("examples/timeout")
        .args([
            "run",
            "scene.yaml",
            "scenarios.yaml",
            "invariants.yaml",
            "--yaml",
        ])
        .output()
        .unwrap();
    let yaml = String::from_utf8(out.stdout).unwrap();
    assert!(!yaml.contains("$serde_json"));
    let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&yaml).unwrap();
    assert_eq!(parsed[0]["requests"], 1000);
}

#[test]
fn an_unused_http_server_does_not_change_the_postgres_pool_identity() {
    let baseline = "actors:
 - id: api
   name: api
   workers: 16
   routes: [{id: submit, endpoint_name: submit, protocol: http1, latency_ms: {p50: 1}}]
   connections: [{target: data, protocol: postgres_simple, timeout_ms: 10, pool: {size: 8}}]
 - id: data
   name: data
   workers: 16
   max_connections: 16
   operations: [{id: query, operation_name: query, protocol: postgres_simple, latency_ms: {p50: 1}}]";
    let traffic = TRAFFIC
        .replace("100ms", "10ms")
        .replace("app.get_ps", "api.submit")
        .replace("app.query", "data.query");
    let file = std::env::temp_dir().join(format!("rlab-identity-{}.yaml", std::process::id()));
    std::fs::write(&file, baseline).unwrap();
    let proposal = baseline.replace("size: 8", "size: 1");
    let both = format!(
        "{proposal}\n   routes: [{{id: web, endpoint_name: web, protocol: http1, latency_ms: {{p50: 1}}}}]"
    );
    let deltas = [&proposal, &both].map(|scene| {
        let r = invoke(
            scene,
            &traffic,
            RULES,
            &["run", "--baseline-scene", file.to_str().unwrap()],
            1,
        );
        r["calibration"]["runs"][0]["introduced"].clone()
    });
    std::fs::remove_file(file).unwrap();
    for delta in deltas {
        assert!(
            delta.to_string().contains("connection_pool_utilization"),
            "{delta}"
        );
    }
}

#[test]
fn actor_names_cannot_convert_replica_counts_to_times() {
    let actor = |name: &str| {
        format!(
            r#"
 - id: {name}
   name: {name}
   workers: 4
   replicas: {{min: 1, max: 2}}
   routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p50: 1}}}}]"#
        )
    };
    let s = format!("actors:{}{}", actor("tick_ps"), actor("tick_ms"));
    let t = "scenarios: [{name: demo, duration: 10ms, workload: [{id: source, journey: tick_ps.get, rps: 1000}]}]";
    for cmd in ["plan", "explore"] {
        let r = invoke_all(
            &s,
            t,
            RULES,
            &[cmd, "--replicas", "tick_ps=1", "--replicas", "tick_ms=2"],
            0,
        );
        let plan = r.get("plan").unwrap_or(&r);
        assert_eq!(plan["pinned"], serde_json::json!({"tick_ps":1,"tick_ms":2}));
    }
}

#[test]
fn duration_errors_preserve_the_units_of_the_input() {
    for field in ["timeout_ms", "network_ms"] {
        let scene = SCENE.replace(
            "timeout_ms: 10, network_ms: 0.000000001",
            &format!("timeout_ms: 10, {field}: 86400001"),
        );
        let scene = scene.replace("timeout_ms: 10, timeout_ms:", "timeout_ms:");
        let e = invoke(&scene, TRAFFIC, RULES, &["run"], 2).to_string();
        assert!(e.contains("86400000 ms, got 86400001 ms"), "{e}");
    }
}

#[test]
fn saved_equal_totals_preserve_new_failures_recoveries_and_windows() {
    let dir = std::env::temp_dir().join(format!("rlab-windows-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let scene = |t| {
        format!(
            "actors: [{{id: api, name: api, workers: 1, routes: [{{id: x, endpoint_name: x, protocol: http1, latency_ms: {{p0: {t}, p100: {t}}}}}]}}]"
        )
    };
    let workload = "scenarios: [{name: demo, duration: 4ms, workload: [{id: arrivals, journey: api.x, rps: 1000}]}]";
    let checks =
        "invariants: [{name: availability, target: api.x, metric: failures, max: 0, window: 1ms}]";
    let baseline = dir.join("baseline");
    std::fs::write(&baseline, scene(2)).unwrap();
    // Pin both deployments to the original in separate studies, with the
    // same timing model. A comparison must use the recorded requests.
    for (name, t) in [("before", 2), ("after", 3)] {
        let path = dir.join(name);
        let r = invoke(
            &scene(t),
            workload,
            checks,
            &[
                "run",
                "--record",
                path.to_str().unwrap(),
                "--baseline-scene",
                baseline.to_str().unwrap(),
            ],
            1,
        );
        assert_eq!(r["failed_requests"], 2);
    }
    let compare = |a: &str, b: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_rlab"))
            .current_dir(&dir)
            .args(["compare", a, b, "--json"])
            .output()
            .unwrap();
        assert!(out.status.success());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let delta = compare("before", "after");
    let control = compare("after", "after");
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(delta["matched"], true, "{delta}");
    assert_eq!(delta["new_failures"], 1);
    assert_eq!(delta["recoveries"], 1);
    let transitions = delta["window_changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| {
            (
                w["start_ms"].as_u64().unwrap(),
                w["end_ms"].as_u64().unwrap(),
                w["change"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(transitions, [(2, 3, "introduced"), (3, 4, "resolved")]);
    assert_eq!(control["new_failures"], 0);
    assert_eq!(control["recoveries"], 0);
    assert_eq!(control["window_changes"], serde_json::json!([]));
}
