//! Exercise the evidence boundary through saved reports and the same CLI
//! agents use. Steady arrivals give exact window counts by inspection.
mod support;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command};
use support::invoke;

const SCENE: &str = "actors:
  - id: handler
    name: api
    workers: 32
    routes: [{id: action, endpoint_name: get, protocol: http1, latency_ms: {p0: 1, p100: 1}}]";
const TRAFFIC: &str = "scenarios:
  - name: load
    duration: 6ms
    workload: [{id: inbound, journey: api.get, rps: 1000, timeout_ms: 5}]";
const RULE: &str = "invariants:
  - {name: fast, target: api.get, metric: latency, window: 3ms, max: 1ms, percentile: 99}";
const NONE: &str = "invariants: []";

struct Case(PathBuf);
impl Case {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("rlab-evidence-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn record(&self, file: &str, scene: &str, traffic: &str, rules: &str, exit: i32) -> Value {
        invoke(
            scene,
            traffic,
            rules,
            &["run", "--record", self.0.join(file).to_str().unwrap()],
            exit,
        )
    }

    fn compare(&self, before: &str, after: &str) -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_rlab"))
            .args(["compare", before, after, "--json"])
            .current_dir(&self.0)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn check<'a>(comparison: &'a Value, key: &str) -> &'a Value {
    comparison["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == key)
        .unwrap()
}

#[test]
fn keep_passes_failures_and_sample_gaps_per_window() {
    let c = Case::new("windows");
    let r = c.record("fast", SCENE, TRAFFIC, RULE, 0);
    let objective = &r["objectives"]["fast"];
    assert_eq!(objective["route_id"], "handler.action");
    let windows = objective["windows"].as_array().unwrap();
    assert_eq!(windows.len(), 2);
    for (i, w) in windows.iter().enumerate() {
        assert_eq!(
            w,
            &json!({"start_ms":3*i, "end_ms":3*i+3, "attempts":3, "eligible":3,
            "failures":0, "latency_ms":1, "outcome":"passed"})
        );
    }
    let slower = SCENE.replace("p0: 1, p100: 1", "p0: 2, p100: 2");
    let r = c.record("slow", &slower, TRAFFIC, RULE, 1);
    assert_eq!(r["objectives"]["fast"]["windows"][1]["outcome"], "failed");
    c.record(
        "expired",
        &SCENE.replace("p0: 1, p100: 1", "p0: 5, p100: 5"),
        TRAFFIC,
        RULE,
        1,
    );
    let unknown = c.compare("expired", "slow");
    let row = check(&unknown, "user.fast api.get");
    assert_eq!(row["before"], "insufficient");
    assert_eq!(row["after"], "failed");
    assert_eq!(row["change"], "insufficient");
    assert_eq!(unknown["introduced"], json!([]));
    let improvement = c.compare("slow", "fast");
    assert_eq!(improvement["resolved"], json!(["user.fast api.get"]));
    let regression = c.compare("fast", "slow");
    assert_eq!(regression["introduced"], json!(["user.fast api.get"]));
}

#[test]
fn removing_or_relaxing_an_objective_cannot_resolve_it() {
    let c = Case::new("definition");
    let scene = SCENE.replace("p0: 1, p100: 1", "p0: 2, p100: 2");
    c.record("failed", &scene, TRAFFIC, RULE, 1);
    c.record("removed", &scene, TRAFFIC, NONE, 0);
    c.record(
        "relaxed",
        &scene,
        TRAFFIC,
        &RULE.replace("max: 1ms", "max: 2ms"),
        0,
    );
    for (other, change) in [("removed", "removed"), ("relaxed", "changed")] {
        let diff = c.compare("failed", other);
        assert_eq!(diff["resolved"], json!([]));
        assert_eq!(diff["same_rules"], false);
        assert_eq!(diff["checks"][0]["change"], change);
        assert_eq!(c.compare(other, "failed")["introduced"], json!([]));
    }
    assert_eq!(
        c.compare("removed", "failed")["checks"][0]["change"],
        "added"
    );
}

#[test]
fn renamed_services_scenarios_and_objectives_report_the_same_failures() {
    let c = Case::new("labels");
    let scene = SCENE.replace("p0: 1, p100: 1", "p0: 5, p100: 5");
    let rule =
        "invariants: [{name: available, target: api.get, metric: failures, max: 0, window: 3ms}]";
    c.record("old", &scene, TRAFFIC, rule, 1);
    c.record(
        "new",
        &scene.replace("api", "web"),
        &TRAFFIC
            .replace("api.", "web.")
            .replace("load\n", "ordinary\n"),
        &rule
            .replace("api.", "web.")
            .replace("available", "reliable"),
        1,
    );
    let diff = c.compare("old", "new");
    assert_eq!(diff["same_workload"], true);
    assert_eq!(diff["same_rules"], true);
    assert_eq!(diff["introduced"], json!([]));
    assert_eq!(diff["resolved"], json!([]));
    assert_eq!(diff["routes"]["web.get"]["before_name"], "api.get");
    assert_eq!(
        check(&diff, "user.reliable web.get")["change"],
        "still_failing"
    );
    assert_eq!(
        check(&diff, "latency_below_timeout web.get")["change"],
        "still_failing"
    );
}

#[test]
fn removing_a_timer_cannot_resolve_its_timeout_violation() {
    let c = Case::new("deadline");
    let scene = SCENE.replace("p0: 1, p100: 1", "p0: 5, p100: 5");
    c.record("timed", &scene, TRAFFIC, NONE, 1);
    c.record(
        "untimed",
        &scene,
        &TRAFFIC.replace(", timeout_ms: 5", ""),
        NONE,
        0,
    );
    let diff = c.compare("timed", "untimed");
    assert_eq!(diff["resolved"], json!([]));
    assert_eq!(diff["same_workload"], false);
    assert_eq!(diff["checks"][0]["change"], "not_applicable");
}

#[test]
fn a_label_starting_with_user_cannot_disguise_a_censored_baseline() {
    let scene = SCENE
        .replace("name: api", "name: user")
        .replace("p0: 1, p100: 1", "p89: 1.75, p98: 2");
    let traffic = TRAFFIC
        .replace("api.get", "user.get")
        .replace("6ms", "2s")
        .replace("timeout_ms: 5", "timeout_ms: 2.05");
    let rules = RULE
        .replace("api.get", "user.get")
        .replace("3ms", "2s")
        .replace("max: 1ms", "max: 5ms, min_samples: 5000");
    let r = invoke(&scene, &traffic, &rules, &["run"], 1);
    let e = &r["calibration"];
    let censored = e["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["insufficient"].to_string().contains("censored"))
        .unwrap();
    assert_eq!(censored["resolved"], json!([]));
    assert_ne!(
        check(censored, "latency_below_timeout user.get")["after"],
        "passed"
    );
    let messages = r["insufficient"].to_string();
    assert!(messages.contains("censored"));
    assert!(messages.contains("eligible samples"));
}

#[test]
fn a_measured_route_keeps_its_fit_when_only_the_label_changes() {
    let c = Case::new("fit");
    let scene = SCENE.to_owned();
    c.record("old", &scene, TRAFFIC, RULE, 0);
    c.record(
        "new",
        &scene.replace("api", "renamed"),
        &TRAFFIC.replace("api", "renamed"),
        &RULE.replace("api", "renamed"),
        0,
    );
    let diff = c.compare("old", "new");
    assert_eq!(diff["same_fit"], true);
    assert_eq!(diff["checks"][0]["change"], "passed");
}

#[test]
fn verify_rare_ranks_on_the_entire_baseline() {
    let scene = SCENE.replace("workers: 32", "workers: 500").replace(
        "latency_ms: {p0: 1, p100: 1}",
        "latency_ms: {p0: 0.99, p99.9995: 1, p100: 1}",
    );
    let traffic = TRAFFIC
        .replace("rps: 1000", "rps: 200000")
        .replace("6ms", "1s");
    let r = invoke(&scene, &traffic, NONE, &["run"], 0);
    let check = &r["calibration"]["models"][0]["checks"]["api.get"];
    assert_eq!(check["observations"], 200_000);
    assert_eq!(check["retained"], 100_000);
    assert_eq!(check["required_observations"], 200_000);
    assert_eq!(check["anchors"][1]["percentile"], "p99.9995");
    assert_eq!(check["anchors"][1]["through"], 200_000);
    let short = invoke(
        &scene,
        &traffic.replace("200000", "199999"),
        NONE,
        &["run"],
        3,
    );
    let reason = short["calibration"]["rejected"][0]["reason"]
        .as_str()
        .unwrap();
    assert!(reason.contains("199999 observations") && reason.contains("200000 observations"));
}

#[test]
fn disconnected_routes_cannot_move_a_frozen_fit() {
    let c = Case::new("rebind");
    let scene = SCENE.to_owned();
    let path = c.0.join("baseline");
    fs::write(&path, &scene).unwrap();
    let extra = format!(
        "{scene}
  - id: aaa
    name: unused
    workers: 1
    routes: [{{id: health, endpoint_name: ping, protocol: http1, latency_ms: {{p0: 10, p100: 10}}}}]"
    );
    let r = invoke(
        &extra,
        TRAFFIC,
        RULE,
        &["run", "--baseline-scene", path.to_str().unwrap()],
        0,
    );
    assert_eq!(r["routes"]["api.get"]["p99_ms"], 1);
    assert_eq!(r["routes"]["unused.ping"]["attempts"], 0);
    assert_eq!(r["calibration"]["runs"][0]["introduced"], json!([]));
}

#[test]
fn one_stream_cannot_hide_timeouts_on_another() {
    let scene = SCENE.replace("p0: 1, p100: 1", "p0: 5, p100: 5");
    let traffic = "scenarios:
  - name: live
    duration: 1s
    workload:
      - {id: first, journey: api.get, rps: 100, timeout_ms: 6}
      - {id: second, journey: api.get, rps: 100, timeout_ms: 5}";
    let r = invoke(&scene, traffic, NONE, &["run"], 1);
    let control = invoke(
        &scene,
        &traffic.replace("timeout_ms: 5", "timeout_ms: 6"),
        NONE,
        &["run"],
        0,
    );
    assert_eq!(r["requests"], 200);
    assert_eq!(r["failed_requests"], 100);
    assert_eq!(r["routes"]["api.get"]["timed_attempts"], 200);
    assert_eq!(control["failed_requests"], 0);
    assert_eq!(r["calibration"]["models"], control["calibration"]["models"]);
}

const CHILD_SCENE: &str = "actors:
  - id: api
    name: api
    workers: 2
    routes:
      - {id: other, endpoint_name: other, protocol: http1, latency_ms: {p0: 2, p100: 2}}
      - {id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 4, p100: 4}}
    connections: [{target: data, protocol: http1, pool: {size: 16}, timeout_ms: 2}]
  - id: data
    name: data
    workers: 16
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 3, p100: 3}}]";

#[test]
fn untimed_work_cannot_supply_a_pass_for_a_missing_timed_call() {
    let c = Case::new("timed");
    let traffic = "scenarios:
  - name: brief
    duration: 1.1ms
    workload:
      - {id: a, journey: api.other, rps: 1000, duration: 1ms}
      - {id: b, journey: api.get, rps: 1000, start: 0.1ms}
      - {id: c, journey: data.get, rps: 1000, duration: 1ms}
    journeys: [{entry: api.get, calls: [{id: fetch, target: data.get}]}]";
    let old = c.record("old", CHILD_SCENE, traffic, NONE, 1);
    let new = c.record(
        "new",
        &CHILD_SCENE.replace("workers: 2", "workers: 1"),
        traffic,
        NONE,
        1,
    );
    assert_eq!(old["routes"]["data.get"]["attempts"], 2);
    assert_eq!(new["routes"]["data.get"]["attempts"], 1);
    let diff = c.compare("old", "new");
    assert_eq!(diff["resolved"], json!([]));
    assert_eq!(
        check(&diff, "latency_below_timeout data.get")["after"],
        "insufficient"
    );
    assert_eq!(old["routes"]["data.get"]["timed_attempts"], 1);
    assert_eq!(new["routes"]["data.get"]["timed_attempts"], 0);
}

#[test]
fn an_unexercised_optional_call_is_unknown_across_runs() {
    let scene = format!(
        "{CHILD_SCENE}
  - id: measured
    name: measured
    workers: 16
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}]"
    );
    let traffic = "scenarios:
  - name: brief
    duration: 1ms
    workload:
      - {id: a, journey: api.get, rps: 1000}
      - {id: b, journey: measured.get, rps: 1000, timeout_ms: 10}
    journeys: [{entry: api.get, calls: [{id: sometimes, target: data.get, probability_ppm: 500000}]}]";
    let r = invoke(&scene, traffic, NONE, &["run"], 1);
    let study = &r["calibration"];
    let key = "latency_below_timeout data.get";
    let rows = study["runs"].as_array().unwrap();
    let missed = rows
        .iter()
        .filter(|r| r["violations"].get(key).is_none())
        .collect::<Vec<_>>();
    assert!(!missed.is_empty() && missed.len() < rows.len());
    assert_eq!(study["unknown_runs"][key], missed.len());
    assert_eq!(study["by_invariant"][key], "insufficient_evidence");
    for r in missed {
        assert_eq!(check(r, key)["after"], "insufficient");
    }
}

#[test]
fn incomplete_calibration_cannot_hide_a_fully_observed_checkout_transition() {
    // At 0 ms the image can start first. Its extra millisecond fills the
    // worker and queue when checkout arrives. The optional call in another
    // service runs in only one run, leaving its deadline undecided.
    let scene = format!(
        "{CHILD_SCENE}
  - id: shop
    name: shop
    workers: 1
    queue: {{capacity: 1}}
    routes:
      - {{id: image, endpoint_name: image, protocol: http1, latency_ms: {{p0: 2, p100: 2}}}}
      - {{id: ping, endpoint_name: ping, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}
      - {{id: checkout, endpoint_name: checkout, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}
  - id: aux
    name: aux
    workers: 2
    routes: [{{id: read, endpoint_name: read, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}]"
    );
    let old = scene.replace(
        "image, protocol: http1, latency_ms: {p0: 2, p100: 2}",
        "image, protocol: http1, latency_ms: {p0: 1, p100: 1}",
    );
    let traffic = "scenarios:
  - name: peak
    duration: 2ms
    workload:
      - {id: a, journey: shop.ping, rps: 1000, duration: 1ms, timeout_ms: 10}
      - {id: b, journey: shop.image, rps: 1000, duration: 1ms, timeout_ms: 10}
      - {id: c, journey: shop.checkout, rps: 1000, start: 1ms, timeout_ms: 10}
      - {id: d, journey: aux.read, rps: 1000, start: 1ms, timeout_ms: 10}
      - {id: e, journey: api.get, rps: 1000, start: 1ms}
    journeys: [{entry: api.get, calls: [{id: sometimes, target: data.get, probability_ppm: 500000}]}]";
    let checkout = "invariants:
  - {name: checkout, target: shop.checkout, metric: success_rate, min: 100%, window: 2ms}";
    let both = format!("{checkout}
  - {{name: unrelated, target: aux.read, metric: success_rate, min: 100%, min_samples: 2, window: 2ms}}");
    let c = Case::new("scope");
    let baseline = c.0.join("baseline");
    fs::write(&baseline, &old).unwrap();
    let mut witnesses = vec![];
    for rules in [checkout, &both] {
        let r = invoke(
            &scene,
            traffic,
            rules,
            &["run", "--baseline-scene", baseline.to_str().unwrap()],
            1,
        );

        let name = "latency_below_timeout data.get";
        assert!(r["calibration"]["unknown_runs"][name].as_u64().unwrap() > 0);
        let row = r["paired"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == "checkout")
            .unwrap();
        assert_eq!(row["status"], "regression", "{row}");
        assert_eq!(row["before"]["failures"], 0);
        assert_eq!(row["after"]["failures"], 1);
        witnesses.push(row.clone());
    }
    assert_eq!(witnesses[0]["before"], witnesses[1]["before"]);
    assert_eq!(witnesses[0]["after"], witnesses[1]["after"]);

    let witness = witnesses[0]["witness"].as_str().unwrap();
    // An incomplete adjacent objective cannot erase the selected witness.
    for (file, model) in [("before", &old), ("after", &scene)] {
        let r = invoke(
            model,
            traffic,
            &both,
            &[
                "run",
                "--baseline-scene",
                baseline.to_str().unwrap(),
                "--record",
                c.0.join(file).to_str().unwrap(),
                "--run-id",
                witness,
            ],
            1,
        );
        assert_eq!(r["paired"]["selected"], witness);
        assert!(!r["insufficient"].as_array().unwrap().is_empty());
    }
    let comparison = c.compare("before", "after");
    assert_eq!(
        check(&comparison, "user.checkout shop.checkout")["change"],
        "introduced"
    );
}

#[test]
fn comparing_two_interpolations_cannot_introduce_a_regression() {
    let c = Case::new("interpolations");
    let baseline = c.0.join("original");
    fs::write(&baseline, SCENE).unwrap();
    let scene = SCENE.replace("p0: 1, p100: 1", "p0: 0, p100: 10");
    let traffic = TRAFFIC
        .replace("6ms", "1s")
        .replace("1000, timeout_ms: 5", "100");
    let rules = RULE.replace("3ms", "1s").replace("1ms", "3ms");
    let report = invoke(
        &scene,
        &traffic,
        &rules,
        &["run", "--baseline-scene", baseline.to_str().unwrap()],
        1,
    );
    let summary = &report["calibration"];
    for curve in ["exponential", "linear"] {
        let run = summary["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| {
                let m = r["model"].as_u64().unwrap() as usize;
                r["pattern"] == "steady"
                    && r["repetition"] == 0
                    && summary["models"][m]["proposed_curve"] == curve
            })
            .unwrap();
        let recording = invoke(
            &scene,
            &traffic,
            &rules,
            &[
                "run",
                "--baseline-scene",
                baseline.to_str().unwrap(),
                "--run-id",
                run["id"].as_str().unwrap(),
                "--record",
                c.0.join(curve).to_str().unwrap(),
            ],
            1,
        );
        assert_eq!(
            recording["objectives"]["fast"]["windows"][0]["outcome"],
            if curve == "linear" {
                "failed"
            } else {
                "passed"
            }
        );
        assert_eq!(c.compare(curve, curve)["matched"], true);
    }
    let report = c.compare("exponential", "linear");
    assert_eq!(report["same_workload"], true);
    assert_eq!(report["same_fit"], false);
    assert_eq!(report["matched"], false);
    assert_eq!(report["introduced"], json!([]));
    assert_eq!(c.compare("linear", "exponential")["resolved"], json!([]));
    assert_eq!(
        check(&report, "user.fast api.get")["change"],
        "incomparable"
    );
}

#[test]
fn disconnected_unfit_traffic_still_participates_in_configuration_checks() {
    let c = Case::new("omitted-configuration");
    let scene = format!(
        "{SCENE}
  - id: stale
    name: stale
    workers: 32
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}]
    connections: [{{target: data, protocol: http1, timeout_ms: 10, pool: {{size: 16}}}}]
  - id: data
    name: data
    workers: 32
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 2, p100: 2}}}}]"
    );
    let traffic = "scenarios:
  - name: live
    duration: 1s
    workload:
      - {id: a, journey: stale.get, rps: 100, timeout_ms: 5}
      - {id: b, journey: api.get, rps: 100}
    journeys: [{entry: stale.get, calls: [{id: fetch, target: data.get}]}]";
    let check = "retry_budget_fits_deadline client -> stale.get -> data.get";
    let compiled = invoke(&scene, traffic, NONE, &["run", "--validate-only"], 1);
    let expected = &compiled["configuration"]["violations"][check];
    assert!(expected.is_object());
    let r = c.record("partial", &scene, traffic, NONE, 1);
    assert_eq!(r["requests"], 100);
    assert_eq!(r["violations"][check], *expected);
    let replay = invoke(
        &scene,
        traffic,
        NONE,
        &["replay", "--scenario", "live", "--at", "50ms"],
        0,
    );
    assert_eq!(replay["violations"][check], *expected);
    let report = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .args(["report", "partial", "--json"])
        .current_dir(&c.0)
        .output()
        .unwrap();
    assert!(report.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&report.stdout).unwrap()[0],
        r
    );
}

#[test]
fn a_direct_stream_cannot_supply_a_pass_for_an_unobserved_dependency_timer() {
    let traffic = "scenarios:
  - name: brief
    duration: 1.1ms
    workload:
      - {id: a, journey: api.other, rps: 1000, duration: 1ms}
      - {id: b, journey: api.get, rps: 1000, start: 0.1ms}
      - {id: c, journey: data.get, rps: 1000, duration: 1ms, timeout_ms: 10}
    journeys: [{entry: api.get, calls: [{id: fetch, target: data.get}]}]";
    let c = Case::new("timed-direct");
    let old = c.record("old", CHILD_SCENE, traffic, NONE, 1);
    let new = c.record(
        "new",
        &CHILD_SCENE.replace("workers: 2", "workers: 1"),
        traffic,
        NONE,
        1,
    );
    assert_eq!(old["routes"]["data.get"]["timed_attempts"], 2);
    assert_eq!(new["routes"]["data.get"]["timed_attempts"], 1);
    assert_eq!(
        new["routes"]["data.get"]["unobserved_timers"],
        json!([
            {"origin":"call","route_id":"api.get","call_id":"fetch","timeout_ms":2}
        ])
    );
    let diff = c.compare("old", "new");
    assert_eq!(diff["resolved"], json!([]));
    assert_eq!(
        check(&diff, "latency_below_timeout data.get")["after"],
        "insufficient"
    );
}

#[test]
fn a_direct_stream_cannot_hide_a_never_exercised_optional_timer() {
    let traffic = "scenarios:
  - name: live
    duration: 1s
    workload:
      - {id: a, journey: api.get, rps: 5}
      - {id: c, journey: data.get, rps: 100, timeout_ms: 10}
    journeys: [{entry: api.get, calls: [{id: fetch, target: data.get, probability_ppm: 1}]}]";
    let r = invoke(
        &CHILD_SCENE.replace("workers: 2", "workers: 32"),
        traffic,
        NONE,
        &["run"],
        3,
    );
    let e = &r["calibration"];
    assert_eq!(e["classification"], "insufficient_evidence");
    assert_eq!(e["unknown_runs"]["latency_below_timeout data.get"], 72);
    assert_eq!(r["routes"]["data.get"]["timed_attempts"], 100);
}

#[test]
fn one_timed_stream_cannot_cover_another_stream_even_with_the_same_timeout() {
    let traffic = "scenarios:
  - name: live
    duration: 1s
    workload:
      - {id: busy, journey: api.get, rps: 100, timeout_ms: 10}
      - {id: spare, journey: api.get, rps: 1, duration: 1ms, timeout_ms: 10}";
    let r = invoke(SCENE, traffic, NONE, &["run"], 0);
    let unknown = r["calibration"]["unknown_runs"]["latency_below_timeout api.get"]
        .as_u64()
        .unwrap();
    assert!(unknown > 0 && unknown < 24);
    let missed = r["calibration"]["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| {
            row["checks"].as_array().unwrap().iter().any(|c| {
                c["key"] == "latency_below_timeout api.get" && c["after"] == "insufficient"
            })
        })
        .unwrap();
    let replay = invoke(
        SCENE,
        traffic,
        NONE,
        &["run", "--run-id", missed["id"].as_str().unwrap()],
        0,
    );
    assert_eq!(
        replay["routes"]["api.get"]["unobserved_timers"],
        json!([
           {"origin":"stream","stream_id":"spare","timeout_ms":10}
        ])
    );
}

#[test]
fn an_unobserved_sibling_cannot_erase_an_observed_timeout() {
    let traffic = "scenarios:
  - name: live
    duration: 1s
    workload: [{id: repeated, journey: api.get, rps: 5}]
    journeys:
      - entry: api.get
        calls:
          - {id: rare, target: data.get, probability_ppm: 1}
          - {id: fetch, target: data.get}";
    let r = invoke(
        &CHILD_SCENE.replace("workers: 2", "workers: 32"),
        traffic,
        NONE,
        &["run"],
        1,
    );
    let first = &r["calibration"]["runs"][0];
    assert_eq!(
        check(first, "latency_below_timeout data.get")["after"],
        "failed"
    );
    assert_eq!(
        r["routes"]["data.get"]["unobserved_timers"][0]["call_id"],
        "rare"
    );
}

#[test]
fn partial_replay_and_queries_distinguish_omission_from_measured_zero() {
    let c = Case::new("partial-replay");
    let scene = format!(
        "{}\n  - id: secondary
    name: other
    workers: 32
    routes: [{{id: handler, endpoint_name: x, protocol: http1, latency_ms: {{p99.9995: 1}}}}]",
        SCENE.replace(
            "}}]",
            "}}, {id: idle, endpoint_name: idle, protocol: http1, latency_ms: {p0: 1, p100: 1}}]"
        )
    );
    let traffic = "scenarios:
  - name: live
    duration: 1s
    workload:
      - {id: a, journey: api.get, rps: 100}
      - {id: b, journey: other.x, rps: 100}";
    let run = invoke(
        &scene,
        traffic,
        NONE,
        &[
            "run",
            "--record",
            c.0.join("partial").to_str().unwrap(),
            "--checkpoint",
            "200ms",
        ],
        3,
    );
    let read = |command: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_rlab"))
            .current_dir(&c.0)
            .args([command, "partial"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let query = |command: &str, args: &[&str]| -> Value {
        let mut args = args.to_vec();
        args.push("--json");
        serde_json::from_str(&read(command, &args)).unwrap()
    };
    let selected = run["calibration"]["selected_run"].as_u64().unwrap() as usize;
    let scope = &run["scope"];
    assert_eq!(scope["run_id"], run["calibration"]["runs"][selected]["id"]);
    assert_eq!(scope["omitted_routes"], json!(["secondary.handler"]));
    assert_eq!(scope["omitted_names"], json!(["other.x"]));
    assert_eq!(run["routes"]["other.x"]["omitted"], true);
    assert_eq!(query("report", &[])[0], run);
    let replay = invoke(
        &scene,
        traffic,
        NONE,
        &["replay", "--scenario", "live", "--at", "500ms"],
        0,
    );
    assert_eq!(replay, query("inspect", &["--at", "500ms"])[0]);
    assert_eq!(replay["requests"], 51);
    assert_eq!(&replay["scope"], scope);
    assert_eq!(replay["gaps"], run["gaps"]);
    assert!(
        replay["insufficient"]
            .to_string()
            .contains("secondary.handler")
    );
    let missing = ["--metric", "route.started", "--route", "other.x"];
    for width in ["1s", "100ms"] {
        let result = query("series", &[&missing[..], &["--bucket", width]].concat());
        assert_eq!(&result["scope"], scope);
        assert_eq!(result["points"], json!([]));
    }
    let idle = query(
        "series",
        &["--metric", "route.started", "--route", "api.idle"],
    );
    assert_eq!(idle["points"][0]["count"], 0);
    let routes = query("series", &["--metric", "route.started"]);
    assert_eq!(&routes["scope"], scope);
    assert!(
        routes["points"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["route"] != "other.x")
    );
    let totals = query("series", &["--metric", "simulation.requests"]);
    assert_eq!(&totals["scope"], scope);
    assert_eq!(totals["points"][0]["count"], 100);
    let events = query("events", &["--target", "other.x"]);
    assert_eq!(&events["scope"], scope);
    assert_eq!(events["events"], json!([]));
    assert!(read("inspect", &["--at", "500ms"]).contains("secondary.handler"));
    assert!(read("report", &[]).contains("OMITTED"));
    assert!(read("series", &missing).contains("other.x"));
    let csv = read(
        "series",
        &["--metric", "simulation.requests", "--format", "csv"],
    );
    assert!(csv.contains("other.x") && csv.contains("partial"));
    let chart: Value = serde_json::from_str(&read(
        "series",
        &[&missing[..], &["--format", "vega-lite"]].concat(),
    ))
    .unwrap();
    assert!(chart["title"].to_string().contains("other.x"));
    assert_eq!(chart["data"]["values"], json!([]));
}
