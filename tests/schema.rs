mod support;

use serde_json::{Value, json};
use support::{invoke, invoke_all};

const SCENE: &str = "
actors:
  - type: service
    name: api
    workers: 16
    routes:
      - {endpoint_name: get, protocol: http1, local_work_ms: 1}
      - {endpoint_name: ping, protocol: http1, local_work_ms: 2}
    connections:
      - {target: db, protocol: postgres_simple, timeout_ms: 20, pool: {size: 16}}
  - type: postgres
    name: db
    workers: 8
    max_connections: 20
    operations:
      - operation_name: read
        protocol: postgres_simple
        local_work_ms: {points: [{percentile: p50, value: 1}, {percentile: p100, value: 3}]}
";

const TRAFFIC: &str = "
scenarios:
  - name: test
    duration: 100ms
    seed: 78
    workload: [{journey: lookup, rps: 1000}]
    journeys:
      - {entry: api.get, alias: lookup, calls: [{target: db.read}]}
      - {entry: api.ping, alias: empty, calls: []}
";

const RULES: &str = "invariants: []";

#[test]
fn explicit_receivers_are_preserved_on_ingress_and_non_http_operations() {
    let g = invoke_all(
        SCENE,
        TRAFFIC,
        RULES,
        &["describe", "--journey", "lookup"],
        0,
    );
    assert_eq!(
        g["nodes"][0]["declarations"],
        json!([{"endpoint_name":"get","protocol":"http1"}])
    );
    assert_eq!(
        g["nodes"][1]["declarations"],
        json!([{"operation_name":"read","protocol":"postgres_simple"}])
    );
    assert_eq!(g["nodes"][1]["routes"], json!(["db.read"]));
    for name in ["empty", "api.ping"] {
        let g = invoke_all(SCENE, TRAFFIC, RULES, &["describe", "--journey", name], 0);
        assert_eq!(g["nodes"][0]["routes"], json!(["api.ping"]));
    }
}

fn rejected(scene: &str, traffic: &str, parts: &[&str]) {
    let v = invoke(scene, traffic, RULES, &["run", "--validate-only"], 2);
    for part in parts {
        assert!(
            v["error"].as_str().unwrap().contains(part),
            "expected {part} in {v}"
        );
    }
}

#[test]
fn check_protocol_even_on_unused_endpoints_and_client_links() {
    invoke(SCENE, TRAFFIC, RULES, &["run", "--validate-only"], 0);
    for (from, to, reason) in [
        ("ping, protocol: http1", "ping", "protocol"),
        (
            "ping, protocol: http1",
            "ping, protocol: postgres_simple",
            "http1",
        ),
        (
            "protocol: postgres_simple\n",
            "protocol: http1\n",
            "postgres_simple",
        ),
        (
            "operation_name: read",
            "endpoint_name: read",
            "endpoint_name",
        ),
        (
            "endpoint_name: get",
            "operation_name: get",
            "operation_name",
        ),
        (
            "endpoint_name: get",
            "endpoint_name: get, call_caches: []",
            "call_caches",
        ),
        ("protocol: http1", "protocol: http3", "http3"),
        ("        protocol: postgres_simple\n", "", "protocol"),
        ("type: postgres", "type: redis", "redis"),
        (
            "points: [{percentile: p50, value: 1}, {percentile: p100, value: 3}]",
            "p100: 3",
            "local_work_ms",
        ),
    ] {
        rejected(&SCENE.replace(from, to), TRAFFIC, &[reason]);
    }
    rejected(
        &SCENE.replace(
            "target: db, protocol: postgres_simple",
            "target: db, protocol: http1",
        ),
        &TRAFFIC.replace("[{target: db.read}]", "[]"),
        &["actors[0].connections[0].protocol", "postgres_simple"],
    );
}

#[test]
fn rejected_cache_options_cannot_silently_change_downstream_load() {
    let scene = SCENE.replace(
        "endpoint_name: get",
        "endpoint_name: get, response_cache: {capacity: 1, ttl_ms: 20, coalesce: true}",
    );
    let keyed = TRAFFIC.replace("rps: 1000", "rps: 1000, keys: {fixed: 2}");
    rejected(&scene, &keyed, &["routes[0]", "response_cache"]);
    rejected(SCENE, &keyed, &["workload[0]", "keys"]);
    rejected(
        SCENE,
        &TRAFFIC.replace("target: db.read", "target: db.read, keys: {count: 10}"),
        &["calls[0]", "keys"],
    );
    rejected(
        SCENE,
        &TRAFFIC.replace("    journeys:", "    invalidations: []\n    journeys:"),
        &["invalidations"],
    );
}

#[test]
fn latency_interpolation_is_opt_in_for_endpoints_and_operations_only() {
    // The rank zero anchor is a bound. Every positive rank between
    // adjacent millisecond values rounds up to the later tick.
    let profile = "{interpolation: linear, points: [{percentile: p0, value: 2}, {percentile: p100, value: 3}]}";
    let db = "{points: [{percentile: p50, value: 1}, {percentile: p100, value: 3}]}";
    let fixed = SCENE
        .replace("local_work_ms: 1", "local_work_ms: 3")
        .replace(db, "3");
    let scene = SCENE
        .replace("local_work_ms: 1", &format!("local_work_ms: {profile}"))
        .replace(db, profile);
    for args in [
        &["run"][..],
        &["replay", "--scenario", "test", "--at", "52ms"],
    ] {
        let expected = invoke(&fixed, TRAFFIC, RULES, args, 0);
        assert_eq!(expected["routes"]["db.read"]["p99_ms"], 3);
        assert_eq!(invoke(&scene, TRAFFIC, RULES, args, 0), expected);
    }
    rejected(
        &SCENE.replace(
            "timeout_ms: 20",
            &format!("timeout_ms: 20, network_ms: {profile}"),
        ),
        TRAFFIC,
        &["network_ms", "interpolation"],
    );
    rejected(
        SCENE,
        &TRAFFIC.replace(
            "rps: 1000",
            &format!(
                "rps: {}",
                profile.replace("{interpolation", "{window: 1s, interpolation")
            ),
        ),
        &["rps", "interpolation"],
    );
}

#[test]
fn reject_unknown_fields_and_ambiguous_live_declarations() {
    rejected("services: {}", TRAFFIC, &["actors"]);
    rejected(SCENE, "scenarios: {}", &["sequence"]);
    rejected(
        &format!("schema_version: 1\n{SCENE}"),
        TRAFFIC,
        &["schema_version"],
    );
    rejected(
        SCENE,
        &format!("schema_version: 1\n{TRAFFIC}"),
        &["schema_version"],
    );
    rejected(
        SCENE,
        &TRAFFIC.replace("{target: db.read}", "db.read"),
        &["calls"],
    );
    rejected(
        &SCENE.replace("name: db", "name: api"),
        TRAFFIC,
        &["actors[0]", "actors[1]"],
    );
    rejected(
        &SCENE.replace("ping", "get"),
        TRAFFIC,
        &["routes[0]", "routes[1]"],
    );
    let link = "      - {target: db, protocol: postgres_simple, timeout_ms: 20, pool: {size: 16}}";
    rejected(
        &SCENE.replace(link, &format!("{link}\n{link}")),
        TRAFFIC,
        &["connections[0]", "connections[1]"],
    );
    rejected(
        SCENE,
        &TRAFFIC.replace("alias: empty", "alias: lookup"),
        &["journeys[0]", "journeys[1]"],
    );
    rejected(
        SCENE,
        &TRAFFIC.replace("api.ping", "api.get"),
        &["journeys[0]", "journeys[1]"],
    );
    rejected(
        SCENE,
        &format!("{TRAFFIC}  - {{name: test, duration: 1s, workload: []}}\n"),
        &["scenarios[0]", "scenarios[1]"],
    );
}

#[test]
fn declaration_order_does_not_change_ids_or_seeded_replay() {
    let mut scene: Value = serde_yaml_ng::from_str(SCENE).unwrap();
    let mut traffic: Value = serde_yaml_ng::from_str(TRAFFIC).unwrap();
    scene["actors"][0]["routes"]
        .as_array_mut()
        .unwrap()
        .reverse();
    scene["actors"][1]["operations"][0]["local_work_ms"]["points"]
        .as_array_mut()
        .unwrap()
        .reverse();
    scene["actors"].as_array_mut().unwrap().reverse();
    traffic["scenarios"][0]["journeys"]
        .as_array_mut()
        .unwrap()
        .reverse();
    for args in [
        &["run"][..],
        &["replay", "--scenario", "test", "--at", "57ms"],
    ] {
        let reference = invoke(SCENE, TRAFFIC, RULES, args, 0);
        assert!(reference["routes"]["db.read"]["attempts"].as_u64().unwrap() >= 57);
        assert_eq!(
            reference,
            invoke(&scene.to_string(), &traffic.to_string(), RULES, args, 0)
        );
    }
}

#[test]
fn percentile_points_require_named_fields_and_unique_numeric_ranks() {
    let bad = "{points: [[p100, 1]]}";
    rejected(
        &SCENE.replace("local_work_ms: 1", &format!("local_work_ms: {bad}")),
        TRAFFIC,
        &["local_work_ms", "points[0]"],
    );
    rejected(
        &SCENE.replace(
            "timeout_ms: 20",
            &format!("timeout_ms: 20, network_ms: {bad}"),
        ),
        TRAFFIC,
        &["network_ms", "points[0]"],
    );
    rejected(
        SCENE,
        &TRAFFIC.replace("rps: 1000", "rps: {window: 1s, points: [[p100, 1000]]}"),
        &["rps", "points[0]"],
    );
    rejected(
        &SCENE.replace("p50", "p100.0"),
        TRAFFIC,
        &["points[0]", "points[1]"],
    );
}

#[test]
fn replica_ranges_follow_their_actor_after_reordering() {
    let mut scene: Value = serde_yaml_ng::from_str(SCENE).unwrap();
    scene["actors"][0]["replicas"] = json!({"min":1,"max":3});
    scene["actors"][1]["replicas"] = json!({"min":2,"max":4});
    let ordered = scene.to_string();
    scene["actors"].as_array_mut().unwrap().reverse();
    for args in [
        &["plan"][..],
        &["run", "--replicas", "api=2", "--replicas", "db=4"],
        &["describe"],
    ] {
        let reference = invoke_all(&ordered, TRAFFIC, RULES, args, 0);
        assert_eq!(
            reference,
            invoke_all(&scene.to_string(), TRAFFIC, RULES, args, 0)
        );
    }
}

#[test]
fn unversioned_inputs_preserve_one_database_read_per_api_call() {
    let report = invoke(SCENE, TRAFFIC, RULES, &["run"], 0);
    assert_eq!(report["requests"], 100);
    assert_eq!(report["routes"]["api.get"]["attempts"], 100);
    assert_eq!(report["routes"]["db.read"]["attempts"], 100);
}

#[test]
fn validate_only_never_executes_traffic_or_creates_recordings() {
    let check = invoke(
        SCENE,
        TRAFFIC,
        RULES,
        &["run", "--validate-only", "--explain"],
        0,
    );
    assert_eq!(check["configuration"]["occurrences"], 0);
    assert!(check["execution"]["summary"].is_string());
    assert!(check.get("requests").is_none());
    let path = std::env::temp_dir().join(format!("rlab-validate-only-{}.rlab", std::process::id()));
    for (flag, value) in [
        ("--record", path.to_str().unwrap()),
        ("--mode", "off"),
        ("--bucket", "1s"),
        ("--checkpoint", "1s"),
        ("--executor", "auto"),
    ] {
        let v = invoke(
            SCENE,
            TRAFFIC,
            RULES,
            &["run", "--validate-only", flag, value],
            2,
        );
        let message = v["error"].as_str().unwrap();
        assert!(
            message.contains(flag) && message.contains("--validate-only"),
            "{message}"
        );
    }
    assert!(!path.exists());
    for args in [
        &["run", "--validate-only", "--validate-only"][..],
        &["plan", "--validate-only"],
        &["run", "--explain"],
        &["validate"],
    ] {
        let v = invoke(SCENE, TRAFFIC, RULES, args, 2);
        assert!(v["error"].as_str().unwrap().contains("--validate-only"));
    }
}

#[test]
fn baseline_scene_requires_one_path_on_an_experiment_command() {
    for (args, reason) in [
        (&["run", "--baseline-scene"][..], "missing value"),
        (
            &["run", "--baseline-scene", "a", "--baseline-scene", "b"],
            "duplicate",
        ),
        (
            &["describe", "--baseline-scene", "a"],
            "use --baseline-scene with run",
        ),
    ] {
        let v = invoke(SCENE, TRAFFIC, RULES, args, 2);
        let message = v["error"].as_str().unwrap();
        assert!(
            message.contains(reason) && message.contains("--baseline-scene"),
            "{message}"
        );
    }
}
