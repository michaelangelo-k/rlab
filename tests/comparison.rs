//! Compare executable workloads. Distinct workloads may produce equal request totals.
mod support;

use rusqlite::Connection;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

const SCENE: &str = "
actors:
  - id: data
    name: data
    workers: 32
    max_connections: 64
    operations:
      - {id: write, operation_name: write, protocol: postgres_simple, latency_ms: {p0: 1, p100: 1}, on_disconnect: continue}
      - {id: read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 3, p100: 3}}
  - id: api
    name: api
    workers: 32
    routes:
      - {id: ping, endpoint_name: ping, protocol: http1, latency_ms: {p0: 1, p100: 1}}
      - id: get
        endpoint_name: get
        protocol: http1
        latency_ms: {p0: 4, p100: 4}
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 40
        pool: {size: 32}
        network_ms: {points: [{percentile: p100, value: 1}]}
";

const TRAFFIC: &str = "
scenarios:
  - name: test
    duration: 20ms
    workload:
      - id: w0001
        journey: landing
        rps: {window: 5ms, points: [{percentile: p100, value: 2000}, {percentile: p90, value: 1000}]}
      - {id: w0002, journey: api.ping, rps: 1000}
    journeys:
      - {entry: api.ping, calls: []}
      - entry: api.get
        alias: landing
        calls: [{id: c0001, target: data.read}, {id: c0002, target: data.write, count: 2}]
  - {name: control, duration: 20ms, workload: [{id: w0001, journey: api.ping, rps: 1000}], journeys: []}
";

struct Case(PathBuf);
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Case {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("rlab-compare-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn record(&self, file: &str, scenario: &str, traffic: &Value) {
        self.record_with_status(file, scenario, traffic, 0)
    }
    fn record_with_status(&self, file: &str, scenario: &str, traffic: &Value, status: i32) {
        support::invoke(
            SCENE,
            &traffic.to_string(),
            "invariants: []",
            &[
                "run",
                "--scenario",
                scenario,
                "--checkpoint",
                "4ms",
                "--record",
                self.0.join(file).to_str().unwrap(),
            ],
            status,
        );
    }

    fn query(&self, args: &[&str], expected: i32) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_rlab"))
            .current_dir(&self.0)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(expected),
            "{args:?} {}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

#[test]
fn comparing_workloads_ignores_declaration_order_and_detects_rate_changes() {
    let c = Case::new("order");
    let mut doc: Value = serde_yaml_ng::from_str(TRAFFIC).unwrap();
    c.record("current", "test", &doc);
    c.record("other_scenario", "control", &doc);
    let compare = |other| c.query(&["compare", "current", other], 0);
    assert_eq!(compare("other_scenario")["same_workload"], false);
    let s = &mut doc["scenarios"][0];
    s["workload"][0]["rps"]["points"]
        .as_array_mut()
        .unwrap()
        .reverse();
    s["journeys"].as_array_mut().unwrap().reverse();
    doc["scenarios"].as_array_mut().unwrap().reverse();
    c.record("reordered", "test", &doc);
    assert_eq!(compare("reordered")["same_workload"], true);
    for (name, pointer) in [
        ("stream", "/scenarios/1/workload"),
        ("call", "/scenarios/1/journeys/0/calls"),
    ] {
        let mut changed = doc.clone();
        changed
            .pointer_mut(pointer)
            .unwrap()
            .as_array_mut()
            .unwrap()
            .reverse();
        c.record(name, "test", &changed);
        let result = compare(name);
        assert_eq!(result["same_workload"], true, "{name}");
        assert_eq!(result["requests"]["delta"], 0, "{name}");
    }
    doc["scenarios"][1]["workload"][0]["rps"]["points"][1]["value"] = json!(2001);
    c.record("different_tail", "test", &doc);
    let result = compare("different_tail");
    assert_eq!(result["requests"]["delta"], 1);
    assert_eq!(result["same_workload"], false);
}

#[test]
fn only_effective_traffic_enters_the_recorded_workload() {
    let c = Case::new("effective");
    let mut doc: Value = serde_yaml_ng::from_str(TRAFFIC).unwrap();
    c.record("plain", "control", &doc);
    let compare = |other| c.query(&["compare", "plain", other], 0);
    let s = &mut doc["scenarios"][1];
    s["workload"][0]["rps"] = json!({"window": "2ms", "points": [
        {"percentile": "p50", "value": 1000}, {"percentile": "p100", "value": 1000}
    ]});
    s["journeys"] = json!([
        {"entry":"api.ping","calls":[{"id":"off","target":"data.write","probability_ppm":0}]},
        {"entry":"api.get","calls":[{"id":"idle","target":"data.read"}]}
    ]);
    s["events"] = json!([{"target":"data","at":"0ms","duration":"5ms","workers":1}]);
    c.record("unused", "control", &doc);
    assert_eq!(compare("unused")["same_workload"], true);
    let graph = c.query(&["graph", "unused"], 0);
    let sites = graph["edges"][0]["calls"].as_array().unwrap();
    assert!(sites.iter().any(|c| c["id"] == "off"));
    assert!(sites.iter().any(|c| c["id"] == "idle"));
    doc["scenarios"][1]["events"][0]["target"] = json!("api");
    c.record("active_event", "control", &doc);
    assert_eq!(compare("active_event")["same_workload"], false);
    doc["scenarios"][1]["events"] = json!([]);
    doc["scenarios"][1]["journeys"][0]["calls"][0]["probability_ppm"] = json!(1);
    // The possible call is so rare that no run exercised its timer.
    c.record_with_status("possible_call", "control", &doc, 3);
    assert_eq!(compare("possible_call")["same_workload"], false);
}

#[test]
fn a_warm_connection_can_observe_an_outage_without_a_call() {
    let c = Case::new("warm");
    let scene = SCENE.replace("pool: {size: 32}", "pool: {size: 32, min_size: 1}");
    let mut doc: Value = serde_yaml_ng::from_str(TRAFFIC).unwrap();
    for (name, events) in [
        ("normal", json!([])),
        (
            "outage",
            json!([{"target":"data","at":"0ms","duration":"20ms","unavailable_replicas":1}]),
        ),
    ] {
        doc["scenarios"][1]["events"] = events;
        let report = support::invoke(
            &scene,
            &doc.to_string(),
            "invariants: []",
            &[
                "run",
                "--scenario",
                "control",
                "--record",
                c.0.join(name).to_str().unwrap(),
            ],
            0,
        );
        assert_eq!(report["routes"]["data.read"]["attempts"], 0);
    }
    let diff = c.query(&["compare", "normal", "outage"], 0);
    assert_eq!(diff["same_workload"], false);
}

#[test]
fn damaged_inputs_are_rejected_without_rewriting_the_recording() {
    let c = Case::new("integrity");
    c.record(
        "current",
        "test",
        &serde_yaml_ng::from_str(TRAFFIC).unwrap(),
    );
    let path = c.0.join("current");
    let inputs = c.query(&["inputs", "current"], 0);
    assert_eq!(inputs["scene"], SCENE);
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE blocks SET checksum=x'' WHERE kind='inputs'", [])
        .unwrap();
    let bytes = fs::read(&path).unwrap();
    let error = c.query(&["inputs", "current"], 2);
    assert!(error["error"].as_str().unwrap().contains("damaged inputs"));
    assert_eq!(bytes, fs::read(path).unwrap());
}

#[test]
fn matching_names_and_route_ids_cannot_bridge_two_receiving_protocols() {
    let c = Case::new("protocol");
    let http = "
actors:
  - id: api
    name: api
    workers: 32
    routes: [{id: x, endpoint_name: x, protocol: http1, latency_ms: {p0: 2, p100: 2}}]
    connections:
      - {target: store, protocol: http1, timeout_ms: 10, pool: {size: 16}}
  - id: store
    name: store
    workers: 32
    routes: [{id: query, endpoint_name: query, protocol: http1, latency_ms: {p0: 1, p100: 1}, response_class: 5xx}]";
    let success = http.replace(", response_class: 5xx", "");
    let pg = success
        .replace("target: store, protocol: http1", "target: store, protocol: postgres_simple")
        .replace(
            "routes: [{id: query, endpoint_name: query, protocol: http1",
            "max_connections: 32\n    operations: [{id: query, operation_name: query, protocol: postgres_simple",
        );
    let traffic = "
scenarios:
  - name: test
    duration: 10ms
    workload: [{id: user, journey: api.x, rps: 1000}]
    journeys: [{entry: api.x, calls: [{id: lookup, target: store.query}]}]";
    let rules =
        "invariants: [{name: reads, target: store.query, metric: failures, max: 0, window: 10ms}]";
    let baseline = c.0.join("original.yaml");
    fs::write(&baseline, http).unwrap();
    let live = support::invoke(
        &pg,
        traffic,
        rules,
        &["run", "--baseline-scene", baseline.to_str().unwrap()],
        3,
    );
    assert!(
        live["calibration"]["rejected"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("changed receiving protocol")
    );
    for (name, scene, status) in [
        ("failed", http, 1),
        ("success", success.as_str(), 0),
        ("pg", pg.as_str(), 0),
    ] {
        let r = support::invoke(
            scene,
            traffic,
            rules,
            &["run", "--record", c.0.join(name).to_str().unwrap()],
            status,
        );
        assert_eq!(r["routes"]["store.query"]["attempts"], 10);
    }
    let control = c.query(&["compare", "failed", "success"], 0);
    assert_eq!(control["matched"], true);
    assert_eq!(control["resolved"], json!(["user.reads store.query"]));
    let changed = c.query(&["compare", "failed", "pg"], 0);
    assert_eq!(changed["matched"], false);
    assert_eq!(changed["same_workload"], false);
    assert_eq!(changed["resolved"], json!([]));
    assert_eq!(changed["window_changes"], json!([]));
    assert!(changed["recoveries"].is_null());
    let reverse = c.query(&["compare", "pg", "failed"], 0);
    assert_eq!(reverse["introduced"], json!([]));
}

#[test]
fn recording_keeps_a_shared_worker_limit_even_when_one_deployment_already_has_it() {
    let c = Case::new("workers");
    let original = "
actors:
  - id: api
    name: api
    workers: 2
    routes: [{id: x, endpoint_name: x, protocol: http1, latency_ms: {p0: 2, p100: 2}}]";
    let change = original.replace("workers: 2", "workers: 1");
    let traffic = "
scenarios:
  - name: test
    duration: 10ms
    workload: [{id: user, journey: api.x, rps: 1000}]
    events: [{target: api, at: 0ms, duration: 1ms, workers: 1}]";
    let rules =
        "invariants: [{name: writes, target: api.x, metric: failures, max: 0, window: 10ms}]";
    let baseline = c.0.join("original.yaml");
    fs::write(&baseline, original).unwrap();
    let live = support::invoke(
        &change,
        traffic,
        rules,
        &["run", "--baseline-scene", baseline.to_str().unwrap()],
        1,
    );
    let first = &live["calibration"]["runs"][0];
    assert_eq!(first["introduced"], json!(["user.writes api.x"]));
    let run_id = first["id"].as_str().unwrap();
    let split = traffic.replace(
        "{target: api, at: 0ms, duration: 1ms, workers: 1}",
        "{target: api, at: 500us, duration: 500us, workers: 1}, \
         {target: api, at: 0ms, duration: 500us, workers: 1}",
    );
    let different = traffic.replace("duration: 1ms", "duration: 2ms");
    for (file, scene, conditions, failures) in [
        ("before", original, traffic, 0),
        ("after", &change, traffic, 5),
        ("split", &change, split.as_str(), 5),
        ("different", &change, different.as_str(), 5),
    ] {
        let report = support::invoke(
            scene,
            conditions,
            rules,
            &[
                "run",
                "--baseline-scene",
                baseline.to_str().unwrap(),
                "--run-id",
                run_id,
                "--record",
                c.0.join(file).to_str().unwrap(),
            ],
            1,
        );
        assert_eq!(report["failed_requests"], failures);
    }
    for file in ["after", "split"] {
        let diff = c.query(&["compare", "before", file], 0);
        assert_eq!(diff["matched"], true);
        assert_eq!(diff["failed_requests"]["delta"], 5);
        assert_eq!(diff["new_failures"], 5);
        assert_eq!(diff["recoveries"], 0);
        assert_eq!(diff["window_changes"][0]["change"], "introduced");
        assert_eq!(diff["introduced"], first["introduced"]);
    }
    let diff = c.query(&["compare", "before", "different"], 0);
    assert_eq!(diff["same_workload"], false);
    assert_eq!(diff["introduced"], json!([]));
}
