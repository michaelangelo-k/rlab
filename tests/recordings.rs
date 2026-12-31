//! Each comparison crosses a process boundary. The reference path never
//! opens the recording. The query path cannot read the original input files.
use rusqlite::Connection;
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

const FILES: [&str; 3] = ["scene.yaml", "scenarios.yaml", "invariants.yaml"];
struct Case(PathBuf);
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Case {
    fn new(inputs: [&str; 3]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rlab-rec-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        for (f, data) in FILES.into_iter().zip(inputs) {
            fs::write(path.join(f), data).unwrap();
        }
        Self(path)
    }
    fn fixture(name: &str) -> Self {
        let data =
            FILES.map(|file| fs::read_to_string(format!("tests/fixtures/{name}/{file}")).unwrap());
        Self::new(data.each_ref().map(String::as_str))
    }
    fn run(&self, args: &[&str], code: i32) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rlab"));
        cmd.current_dir(&self.0).arg(args[0]);
        if matches!(args[0], "run" | "replay" | "explore") {
            cmd.args(FILES);
        }
        let output = cmd.args(&args[1..]).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(code),
            "{args:?} {} {}",
            String::from_utf8_lossy(&output.stdout[..output.stdout.len().min(512)]),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }
    fn json(&self, args: &[&str], code: i32) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        serde_json::from_slice(&self.run(&a, code).stdout).unwrap()
    }
    fn record(&self, period: u64, code: i32) -> u64 {
        let raw = self.run(&["run", "--json"], code);
        let out = self.run(
            &[
                "run",
                "--record",
                "test.rlab",
                "--checkpoint",
                &format!("{period}ms"),
                "--json",
            ],
            code,
        );
        assert!(raw.stdout == out.stdout, "observation changed execution");
        let meta = self.json(&["metadata", "test.rlab"], 0);
        let end = meta["end_ms"].as_f64().unwrap().ceil() as u64;
        assert_eq!(meta["checkpoints"], end.div_ceil(period));
        assert!(self.run(&["report", "test.rlab", "--json"], 0).stdout == raw.stdout);
        end
    }
    fn check(&self, id: &str, t: u64, period: u64, format: &str) {
        let at = format!("{t}ms");
        let reference = self.run(&["replay", "--scenario", id, "--at", &at, format], 0);
        let saved = self.run(&["inspect", "test.rlab", "--at", &at, format, "--trace"], 0);
        let trace: Value = serde_json::from_slice(&saved.stderr).unwrap();
        assert_eq!(trace["checkpoint_ms"], t / period * period);
        assert!(trace["events_executed"].as_u64().unwrap() > 0);
        assert!(
            reference.stdout == saved.stdout,
            "{id} {at} {format} diverged at byte {:?}",
            reference
                .stdout
                .iter()
                .zip(&saved.stdout)
                .position(|(a, b)| a != b)
        );
    }
    fn rows(&self, metric: &str, args: &[&str]) -> Vec<Value> {
        let mut params = vec!["series", "test.rlab", "--metric", metric];
        params.extend(args);
        self.json(&params, 0)["points"].as_array().unwrap().clone()
    }
}

#[test]
fn resume_matches_every_output_byte_at_boundaries_during_failures_and_after_traffic_stops() {
    for (fixture, id, period, ticks) in [
        (
            "cancel",
            "burst",
            100,
            &[0, 99, 100, 101, 199, 200, 201, 2099][..],
        ),
        (
            "chain",
            "promotion",
            100,
            &[0, 399, 400, 459, 460, 499, 500, 501, 600, 1000][..],
        ),
        (
            "warm",
            "morning",
            500,
            &[1, 10, 499, 500, 501, 2499, 2500][..],
        ),
        (
            "retry",
            "slowdown",
            1000,
            &[999, 1000, 1001, 2673, 4009, 5009, 7999][..],
        ),
    ] {
        let case = Case::fixture(fixture);
        let end = case.record(period, 1);
        for &t in ticks {
            case.check(id, t, period, "--json");
        }
        case.check(id, end - 1, period, "--yaml");
        case.check(id, end - 1, period, "--json");
        let err = case.json(&["inspect", "test.rlab", "--at", &format!("{end}ms")], 2);
        assert!(err["error"].as_str().unwrap().contains("beyond"));
    }
}

const SCENE:&str="
actors:
  - id: edge
    name: edge
    replicas: 2
    workers: 4
    queue: {capacity: 3}
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}]
    connections:
      - target: data
        protocol: http1
        balance: random
        network_ms: 0
        dns_ttl_ms: 4
        cancel_ms: 3
        timeout_ms: 5
        retry: {max_attempts: 3, initial_delay_ms: 2, backoff: exponential, jitter: full}
        pool: {size: 3, queue_capacity: 4, acquire_timeout_ms: 2, discipline: lifo, min_size: 1, idle_timeout_ms: 2, max_lifetime_ms: 8}
  - id: data
    name: data
    replicas: 2
    workers: 2
    queue: {capacity: 3}
    routes:
      - id: read
        endpoint_name: read
        protocol: http1
        latency_ms: {p0: 1, p100: 1}
      - {id: touch, endpoint_name: touch, protocol: http1, latency_ms: {p0: 1, p100: 1}, on_disconnect: continue}
";
const TRAFFIC: &str = "
scenarios:
  - name: stress
    duration: 36ms
    workload:
      - id: w0001
        journey: edge.get
        rps:
          window: 4ms
          points: [{percentile: p50, value: 1200}, {percentile: p100, value: 2300}]
        timeout_ms: 12
    journeys:
      - entry: edge.get
        calls:
          - {target: data.read, count: 2, id: read}
          - {id: c0002, target: data.touch, after: [read]}
    events:
      - {target: data, at: 7ms, duration: 8ms, unavailable_replicas: 1}
      - {target: data, at: 16ms, duration: 5ms, workers: 1}
";
const RULES: &str =
    "invariants: [{name: reads, target: edge.get, metric: failures, max: 0, window: 6ms}]";

#[test]
fn checkpoints_preserve_overlaps_stale_messages_retries_and_session_expiry() {
    for period in [1, 7, 11] {
        let c = Case::new([SCENE, TRAFFIC, RULES]);
        let end = c.record(period, 1);
        assert!(end > 36);
        for t in 0..end {
            c.check("stress", t, period, "--json");
        }
        let report = c.json(&["report", "test.rlab"], 0);
        assert!(
            report[0]["routes"]["data.read"]["detached"]
                .as_u64()
                .unwrap()
                > 0
        );
        let retries = c.rows("route.retries", &["--route", "data.read"]);
        assert!(retries[0]["count"].as_u64().unwrap() > 0);
        let violations = c.rows("invariant.violations", &["--bucket", "1ms"]);
        let sum = violations
            .iter()
            .map(|r| r["count"].as_u64().unwrap())
            .sum::<u64>();
        assert_eq!(report[0]["occurrences"], sum);
    }
}

#[test]
fn copy_is_self_contained_and_damaged_checkpoint_is_never_replaced_by_a_full_rerun() {
    let c = Case::new([SCENE, TRAFFIC, RULES]);
    c.record(5, 1);
    let at = ["inspect", "test.rlab", "--at", "17ms", "--json"];
    let expected = c.run(&at, 0);
    c.json(&["run", "--record", "test.rlab"], 2);
    let isolated = Case::new(["invalid"; 3]);
    fs::copy(c.0.join("test.rlab"), isolated.0.join("test.rlab")).unwrap();
    drop(c);
    assert_eq!(isolated.run(&at, 0).stdout, expected.stdout);
    let db = Connection::open(isolated.0.join("test.rlab")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE blocks SET payload=X'00' WHERE kind='checkpoint' AND start=X'000000037E11D600'",
            []
        )
        .unwrap(),
        1
    );
    assert!(
        isolated.json(&at[..4], 2)["error"]
            .as_str()
            .unwrap()
            .contains("damaged checkpoint")
    );
    isolated.json(&["inspect", "test.rlab", "--at", "14ms"], 0);
    db.execute_batch("PRAGMA application_id=9").unwrap();
    assert!(
        isolated.json(&["metadata", "test.rlab"], 2)["error"]
            .as_str()
            .unwrap()
            .contains("recording format")
    );
}

#[test]
fn stored_aggregation_matches_fine_replay_for_all_metrics_including_partial_last_bucket() {
    let c = Case::new([SCENE, TRAFFIC, RULES]);
    c.json(
        &[
            "run",
            "--record",
            "test.rlab",
            "--bucket",
            "3ms",
            "--checkpoint",
            "5ms",
        ],
        1,
    );
    c.json(
        &[
            "run",
            "--record",
            "other.rlab",
            "--bucket",
            "7ms",
            "--checkpoint",
            "4ms",
        ],
        1,
    );
    for metric in c.json(&["metrics"], 0).as_array().unwrap() {
        let id = metric["metric"].as_str().unwrap();
        assert!(!id.starts_with("cache."), "unexpected metric {id}");
        // This fixture has no database. Separate cases exercise database metrics.
        if id.starts_with("database.") {
            continue;
        }
        let stored = c.rows(id, &["--bucket", "12ms"]);
        let replayed = c.json(
            &["series", "other.rlab", "--metric", id, "--bucket", "12ms"],
            0,
        );
        assert_eq!(replayed["source"], "replay");
        assert_eq!(replayed["points"], Value::Array(stored), "{id}");
    }
}

#[test]
fn a_zero_duration_peak_and_a_held_session_have_distinct_occupancy() {
    let c = Case::new([
        "actors:
  - id: edge
    name: edge
    workers: 1
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 0, p100: 0}}]
    connections:
      - {target: pg, protocol: postgres_simple, timeout_ms: 10, pool: {size: 1, idle_timeout_ms: 4}}
  - id: pg
    name: pg
    workers: 1
    max_connections: 1
    operations: [{id: read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 0, p100: 0}}]",
        "scenarios:
  - name: once
    duration: 7ms
    workload: [{id: w0001, journey: edge.get, rps: 1000, duration: 1ms}]
    journeys: [{entry: edge.get, calls: [{id: c0001, target: pg.read}]}]",
        "invariants: []",
    ]);
    c.json(&["run", "--record", "test.rlab", "--bucket", "2ms"], 1);
    let q = ["--bucket", "8ms"];
    for (name, peak) in [("simulation.live_operations", 2), ("replica.inflight", 1)] {
        let rows = c.rows(name, &q);
        assert!(!rows.is_empty());
        for row in rows {
            assert_eq!(row["max"], 0);
            assert_eq!(row["transition_peak"], peak);
        }
    }
    let busy = &c.rows("pool.busy", &q)[0];
    assert_eq!(busy["max"], 0);
    assert_eq!(busy["transition_peak"], 1);
    assert_eq!(busy["first_touch_ms"], 0);
    assert_eq!(busy["at_capacity_ms"], 0);
    for metric in ["pool.open_connections", "database.open_connections"] {
        let row = &c.rows(metric, &q)[0];
        assert_eq!(row["at_capacity_ms"], 4);
        assert_eq!(row["mean"], 4. / 7.);
        assert_eq!(row["first_at_capacity_ms"], 0);
        assert_eq!(row["episodes"], 1);
        assert_eq!(row["last"], 0);
    }
}

#[test]
fn protocol_status_and_histogram_counts_reconcile_with_results_across_buckets() {
    let c = Case::fixture("warm");
    let end = c.record(1000, 1);
    let report = c.json(&["report", "test.rlab"], 0);
    let route = "orders.insert";
    let count = |id: &str, filter: &[&str]| {
        c.rows(id, filter)
            .iter()
            .map(|v| v["count"].as_u64().unwrap())
            .sum::<u64>()
    };
    assert_eq!(count("route.rps", &["--route", route]), 10_000);
    assert_eq!(
        count(
            "route.rps",
            &["--route", route, "--status", "connection_limit"]
        ),
        5000
    );
    assert_eq!(
        count("route.rps", &["--route", route, "--status", "failed"]),
        5000
    );
    assert_eq!(count("route.latency_ms", &["--route", route]), 5000);
    assert_eq!(count("database.refused", &[]), 5000);
    assert_eq!(report[0]["failed_requests"], 5000);
    let t = c.rows("route.rps", &["--route", route, "--status", "ok"]);
    let last = t.last().unwrap();
    let duration = last["duration_ms"].as_f64().unwrap();
    assert_eq!(duration.ceil() as u64, end - 2000);
    assert!(
        (last["rps"].as_f64().unwrap() - last["count"].as_f64().unwrap() * 1000. / duration).abs()
            < 1e-8
    );
    let zoom = c.rows(
        "database.open_connections",
        &["--from", "1009ms", "--to", "1012ms", "--bucket", "1ms"],
    );
    for row in zoom {
        let t = row["start_ms"].as_u64().unwrap();
        let frame = c.json(
            &["replay", "--scenario", "morning", "--at", &format!("{t}ms")],
            0,
        );
        assert_eq!(
            row["last"],
            frame[0]["snapshot"]["actors"]["orders-0"]["open"]
        );
    }
}

#[test]
fn recording_preserves_all_starts_and_outcomes_at_every_resolution() {
    let c = Case::new([SCENE, TRAFFIC, RULES]);
    let detail = c.json(&["run", "--record", "test.rlab"], 1);
    let summary = c.json(
        &["run", "--record", "metrics.rlab", "--checkpoint", "1ms"],
        1,
    );
    assert_eq!(detail, summary);
    c.json(&["inspect", "metrics.rlab", "--at", "0ms"], 0);
    let mut offset = 0;
    let mut ids = std::collections::BTreeSet::new();
    loop {
        let events = c.json(
            &[
                "events",
                "test.rlab",
                "--limit",
                "17",
                "--offset",
                &offset.to_string(),
            ],
            0,
        );
        for e in events["events"].as_array().unwrap() {
            if matches!(e["kind"].as_str(), Some("start" | "retry")) {
                assert!(ids.insert(e["operation"].as_u64().unwrap()));
            }
        }
        let Some(n) = events["next_offset"].as_u64() else {
            break;
        };
        offset = n;
    }
    assert_eq!(ids.len() as u64, detail[0]["operations"]);
    let comparison = c.json(&["compare", "test.rlab", "metrics.rlab"], 0);
    assert_eq!(comparison["failed_requests"]["delta"], 0);
    assert_eq!(comparison["same_rules"], true);
    let bad = c.json(&["run", "--record", "zero.rlab", "--checkpoint", "0ms"], 2);
    assert!(bad["error"].is_string());
    assert!(!c.0.join("zero.rlab").exists());
}

#[test]
fn cli_flags_cannot_be_consumed_as_recording_filenames_and_filters_are_checked() {
    let c = Case::new([SCENE, TRAFFIC, RULES]);
    c.json(&["run", "--record"], 2);
    assert!(!c.0.join("--json").exists());
    c.record(5, 1);
    let retired = c.json(&["series", "test.rlab", "--metric", "cache.hits"], 2);
    assert!(retired["error"].as_str().unwrap().contains("metric"));
    c.json(&["events", "test.rlab", "--kind", "deaddline"], 2);
    c.json(&["events", "test.rlab", "--target", "daeata.read"], 2);
    c.json(&["graph", "test.rlab", "--service", "edge"], 0);
}

#[test]
fn all_structured_reports_match_in_json_and_yaml_and_export_data_is_usable() {
    let c = Case::new([SCENE, TRAFFIC, RULES]);
    c.record(7, 1);
    for args in [
        &["inspect", "test.rlab", "--at", "20ms"][..],
        &["metadata", "test.rlab"],
        &["inputs", "test.rlab"],
        &["results", "test.rlab"],
        &["report", "test.rlab"],
        &["metrics"],
        &["capabilities"],
        &["graph", "test.rlab"],
        &["events", "test.rlab"],
        &[
            "series",
            "test.rlab",
            "--bucket",
            "7ms",
            "--metric",
            "route.rps",
        ],
        &["series", "test.rlab", "--metric", "route.latency_ms"],
    ] {
        let json = c.json(args, 0);
        let mut a = args.to_vec();
        a.push("--yaml");
        let yaml: Value = serde_yaml_ng::from_slice(&c.run(&a, 0).stdout).unwrap();
        assert_eq!(json, yaml, "{args:?}");
    }
    let csv = c.run(
        &[
            "series",
            "test.rlab",
            "--metric",
            "route.latency_ms",
            "--format",
            "csv",
        ],
        0,
    );
    let text = String::from_utf8(csv.stdout).unwrap();
    assert!(text.contains("p99") && text.contains("histogram"));
}

#[test]
fn vega_lite_charts_preserve_each_metric_and_its_series_boundaries() {
    let mixed = SCENE
        .replace("  - id: data", "      - {target: data, protocol: postgres_simple, timeout_ms: 5, pool: {size: 4}}\n  - id: data")
        + "    max_connections: 20
    operations: [{id: query, operation_name: query, protocol: postgres_simple, latency_ms: {p0: 1, p100: 1}}]";
    let traffic = TRAFFIC.replace(
        "    events:",
        "          - {target: data.query, id: query}\n    events:",
    );
    let c = Case::new([&mixed, &traffic, RULES]);
    c.record(1000, 1);
    let metrics = c.json(&["metrics"], 0);
    let metrics = metrics.as_array().unwrap();
    for required in [
        "route.rps",
        "route.latency_ms",
        "route.retries",
        "replica.inflight",
        "database.open_connections",
        "pool.open_connections",
        "pool.busy",
        "invariant.violations",
    ] {
        assert!(
            metrics.iter().any(|m| m["metric"] == required),
            "{required}"
        );
    }
    for metric in metrics {
        let id = metric["metric"].as_str().unwrap();
        let y = match metric["kind"].as_str().unwrap() {
            "rate" => "rps",
            "gauge" => "max",
            "histogram" => "p99",
            "counter" => "count",
            "ratio" => "ratio",
            other => panic!("missing chart expectation for {other}"),
        };
        let out = c.run(
            &[
                "series",
                "test.rlab",
                "--metric",
                id,
                "--format",
                "vega-lite",
            ],
            0,
        );
        let mut chart: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(chart["title"], id);
        assert_eq!(chart["encoding"]["x"]["field"], "start_ms");
        assert_eq!(chart["encoding"]["y"]["field"], y, "{id}");
        assert_eq!(chart["encoding"]["color"]["field"], "series");
        let values = chart["data"]["values"].as_array_mut().unwrap();
        if id == "pool.busy" {
            for protocol in ["http1", "postgres_simple"] {
                assert!(values.iter().any(|row| row["destination"] == "data"
                    && row["replica"] == 0
                    && row["protocol"] == protocol));
            }
        }
        let mut identities = std::collections::BTreeSet::new();
        for value in values.iter_mut() {
            let label = value.as_object_mut().unwrap().remove("series").unwrap();
            let at = value["start_ms"].as_u64().unwrap();
            assert!(
                identities.insert((at, label.as_str().unwrap().to_owned())),
                "colliding series in {id}"
            );
            assert!(value.get(y).is_some(), "{id} missing {y}");
        }
        assert!(!values.is_empty());
        assert_eq!(values, &c.rows(id, &[]), "{id}");
    }
}

#[test]
fn missing_event_chunks_are_errors_even_when_surrounding_ticks_are_intact() {
    let c = Case::new([SCENE, TRAFFIC, RULES]);
    c.json(&["run", "--record", "test.rlab", "--bucket", "2ms"], 1);
    let db = Connection::open(c.0.join("test.rlab")).unwrap();
    let n = db
        .execute(
            "DELETE FROM blocks WHERE kind='events' AND start=(SELECT MIN(start) FROM blocks WHERE kind='events')",
            [],
        )
        .unwrap();
    assert_eq!(n, 1);
    c.json(&["events", "test.rlab", "--from", "2ms", "--to", "4ms"], 2);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "large finalization guard")]
fn final_window_guard_aborts_before_linking_a_recording() {
    use std::fmt::Write;
    let mut rules = "invariants:\n".to_string();
    for i in 0..50_001 {
        writeln!(
            rules,
            "  - {{name: k{i}, target: a.get, metric: attempts, max: 0, window: 1ms}}"
        )
        .unwrap();
    }
    let c = Case::new([
        "actors:
  - id: a
    name: a
    workers: 4
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 0, p100: 0}}]",
        "scenarios: [{name: demo, duration: 1ms, workload: [{id: w0001, journey: a.get, rps: 1000}]}]",
        &rules,
    ]);
    let err = c.json(&["run", "--record", "test.rlab"], 2);
    assert!(err["error"].as_str().unwrap().contains("50000"));
    assert_eq!(fs::read_dir(&c.0).unwrap().count(), 3);
}

#[test]
fn an_intact_checkpoint_from_another_scene_must_not_pass_integrity_checks() {
    let c = Case::new([SCENE, TRAFFIC, RULES]);
    c.record(5, 1);
    let b = Case::new([&SCENE.replace("workers: 4", "workers: 3"), TRAFFIC, RULES]);
    b.record(5, 1);
    let db = Connection::open(c.0.join("test.rlab")).unwrap();
    db.execute(
        "ATTACH ?1 AS other",
        [b.0.join("test.rlab").to_str().unwrap()],
    )
    .unwrap();
    assert_eq!(db.execute("INSERT OR REPLACE INTO main.blocks SELECT * FROM other.blocks WHERE kind='checkpoint' AND start=X'000000037E11D600'",[]).unwrap(),1);
    let err = c.json(&["inspect", "test.rlab", "--at", "16ms"], 2);
    assert!(
        err["error"]
            .as_str()
            .unwrap()
            .contains("damaged checkpoint")
    );
}

#[test]
fn a_sweep_checks_all_destination_paths_then_publishes_separately_queryable_runs() {
    let c = Case::new([
        &SCENE.replace(
            "    replicas: 2\n    workers: 4",
            "    replicas: {min: 1, max: 2}\n    workers: 4",
        ),
        TRAFFIC,
        RULES,
    ]);
    let conflict = c.0.join("budget.1.rlab");
    fs::write(&conflict, "keep me").unwrap();
    c.json(&["explore", "--record", "budget"], 2);
    assert!(!c.0.join("budget.0.rlab").exists());
    assert_eq!(fs::read_to_string(conflict).unwrap(), "keep me");
    let sweep = c.json(&["explore", "--record", "grid", "--checkpoint", "5ms"], 1);
    for row in sweep["configurations"].as_array().unwrap() {
        let path = row["recording"].as_str().unwrap();
        let selection = format!("edge={}", row["replicas"]["edge"]);
        assert_eq!(c.json(&["report", path], 0), row["reports"]);
        assert_eq!(
            c.json(&["inspect", path, "--at", "15ms"], 0),
            c.json(
                &[
                    "replay",
                    "--scenario",
                    "stress",
                    "--replicas",
                    &selection,
                    "--at",
                    "15ms"
                ],
                0
            )
        );
    }
}

#[test]
fn response_classes_and_transport_failures_are_distinct_and_documented() {
    let c = Case::new([
        "actors:
  - id: public
    name: public
    workers: 32
    routes:
      - {id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 0, p100: 0}}
      - {id: moved, endpoint_name: moved, protocol: http1, latency_ms: {p0: 1, p100: 1}, response_class: 3xx}
      - {id: invalid, endpoint_name: invalid, protocol: http1, latency_ms: {p0: 1, p100: 1}, response_class: 4xx}
      - {id: failed, endpoint_name: failed, protocol: http1, latency_ms: {p0: 2, p100: 2}, response_class: 5xx}
      - {id: slow, endpoint_name: slow, protocol: http1, latency_ms: {p0: 3, p100: 3}, response_class: 5xx}",
        "scenarios:
  - name: classes
    duration: 7ms
    workload:
      - {id: w0001, journey: public.get, rps: 1000}
      - {id: w0002, journey: public.moved, rps: 1000}
      - {id: w0003, journey: public.invalid, rps: 1000}
      - {id: w0004, journey: public.failed, rps: 1000}
      - {id: w0005, journey: public.slow, rps: 1000, timeout_ms: 3}",
        "invariants: []",
    ]);
    let r = c.json(&["run", "--record", "test.rlab"], 1);
    assert_eq!(r[0]["failed_requests"], 21);
    for (name, class) in [
        ("get", "2xx"),
        ("moved", "3xx"),
        ("invalid", "4xx"),
        ("failed", "5xx"),
        ("slow", "timeout"),
    ] {
        let points = c.rows("route.rps", &["--route", &format!("public.{name}")]);
        let observed = points
            .iter()
            .filter(|row| row["count"] != 0)
            .collect::<Vec<_>>();
        assert_eq!(observed.len(), 1);
        assert_eq!(observed[0]["count"], 7);
        assert_eq!(observed[0]["status"], class);
    }
    let manual = include_str!("../docs/reference/metrics.md");
    for id in c.json(&["metrics"], 0).as_array().unwrap() {
        let name = id["metric"].as_str().unwrap();
        assert!(manual.contains(&format!("| `{name}` |")), "missing {name}");
    }
}
