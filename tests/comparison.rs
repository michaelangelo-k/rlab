//! Compare complete declarations. Different workloads may produce equal request totals.
mod support;

use rusqlite::Connection;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};

const SCENE: &str = "
actors:
  - type: postgres
    name: data
    workers: 32
    max_connections: 64
    operations:
      - {operation_name: write, protocol: postgres_simple, local_work_ms: 1, on_disconnect: continue}
      - {operation_name: read, protocol: postgres_simple, local_work_ms: 3}
  - type: service
    name: api
    workers: 32
    routes:
      - {endpoint_name: ping, protocol: http1, local_work_ms: 1}
      - endpoint_name: get
        protocol: http1
        local_work_ms: {points: [{percentile: p90, value: 1}, {percentile: p100, value: 2}]}
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 40
        pool: {size: 16}
        network_ms: {points: [{percentile: p100, value: 1}]}
";

const TRAFFIC: &str = "
scenarios:
  - name: test
    duration: 20ms
    workload:
      - journey: landing
        rps: {window: 5ms, points: [{percentile: p100, value: 2000}, {percentile: p90, value: 1000}]}
      - {journey: api.ping, rps: 1000}
    journeys:
      - {entry: api.ping, calls: []}
      - entry: api.get
        alias: landing
        calls: [{target: data.read}, {target: data.write, count: 2}]
  - {name: control, duration: 20ms, workload: [{journey: api.ping, rps: 1000}], journeys: []}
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
            0,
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
fn comparing_workloads_preserves_execution_order_but_ignores_declaration_order() {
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
        assert_eq!(compare(name)["same_workload"], false, "{name}");
    }
    doc["scenarios"][1]["workload"][0]["rps"]["points"][1]["value"] = json!(2001);
    c.record("different_tail", "test", &doc);
    let result = compare("different_tail");
    assert_eq!(result["requests"]["delta"], 0);
    assert_eq!(result["same_workload"], false);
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
