//! Exercise the real CLI twice with identical documents. Compare the entire
//! process output, then check independent predictions to catch common errors.
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

struct Case(PathBuf);
impl Case {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "rlab-execution-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn write(&self, scene: &Value, scenario: &Value, objectives: &str, yaml: bool) {
        for (file, value) in [("s", scene), ("w", scenario)] {
            let bytes = if yaml {
                serde_yaml_ng::to_string(value).unwrap()
            } else {
                value.to_string()
            };
            fs::write(self.0.join(file), bytes).unwrap();
        }
        fs::write(self.0.join("i"), objectives).unwrap();
    }
    fn cmd(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rlab"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap()
    }
    fn run(&self, engine: &str, format: &str) -> Output {
        self.cmd(&["run", "s", "w", "i", "--executor", engine, format])
    }
    fn compare(&self, format: &str) -> Value {
        let expected = self.run("reference", format);
        assert!(
            matches!(expected.status.code(), Some(0 | 1 | 3)),
            "{}",
            String::from_utf8_lossy(&expected.stdout)
        );
        for engine in ["fanout", "auto"] {
            let out = self.run(engine, format);
            assert_eq!(
                out.status,
                expected.status,
                "{}",
                String::from_utf8_lossy(&out.stdout)
            );
            assert_eq!(out.stderr, expected.stderr);
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                String::from_utf8_lossy(&expected.stdout)
            );
        }
        serde_yaml_ng::from_slice::<Value>(&expected.stdout).unwrap()[0].clone()
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

const NONE: &str = "invariants: []";
#[path = "support/star.rs"]
mod fanout_fixture;
use fanout_fixture::star;

#[test]
fn frame_scan_budget_includes_the_last_tick_of_drain() {
    let c = Case::new();
    let (mut scene, mut traffic) = star(0, 0, 1, 42);
    // 99,999 replicas and one stream cost 100,000 units per tick.
    // One request at tick zero keeps the simulation running until it finishes.
    scene["actors"][0]["replicas"] = json!(99_999);
    traffic["scenarios"][0]["workload"][0]["rps"] = json!(1000);
    for work in [1_000_000, 1_000_001] {
        scene["actors"][0]["routes"][0]["local_work_ms"] = json!(work);
        c.write(&scene, &traffic, NONE, false);
        let out = c.run("reference", "--json");
        let r: Value = serde_json::from_slice(&out.stdout).unwrap();
        if work == 1_000_000 {
            assert!(out.status.success(), "{r}");
            assert_eq!(r[0]["tick_ms"], work);
            assert_eq!(r[0]["requests"], 1);
            assert_eq!(r[0]["failed_requests"], 0);
        } else {
            assert_eq!(out.status.code(), Some(2), "{r}");
            assert_eq!(
                r["error"],
                "frame scan budget exceeded. Reduce duration or replica count"
            );
        }
    }
}

#[test]
fn old_deadlines_do_not_exhaust_the_calendar() {
    let c = Case::new();
    let (mut scene, mut traffic) = star(0, 0, 2100, 42);
    scene["actors"][0]["routes"][0]["local_work_ms"] = json!(2);
    traffic["scenarios"][0]["workload"][0]["deadline_ms"] = json!(5000);
    c.write(&scene, &traffic, NONE, false);
    let out = c.cmd(&["run", "s", "w", "i", "--json"]);
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(out.status.success(), "{r}");
    assert_eq!(r[0]["requests"], 2100000);
    assert_eq!(r[0]["peak_live_operations"], 2000);
    assert_eq!(r[0]["operation_ms"], 4200000);
    assert_eq!(r[0]["failed_requests"], 0);
}

#[test]
fn saturation_counts_transient_launches_and_only_new_crossings() {
    let c = Case::new();
    let (scene, traffic) = star(100, 1, 1, 42);
    c.write(&scene, &traffic, NONE, false);
    let r = c.compare("--json");
    assert_eq!(r["operations"], 2099);
    assert_eq!(r["failed_requests"], 999);
    assert_eq!(r["peak_live_operations"], 1101);
    let pool = &r["violations"]["connection_pool_utilization s0-0 -> s1"];
    assert_eq!(pool["first_ms"], 0);
    assert_eq!(pool["occurrences"], 1);
}

#[test]
fn seeded_fanout_matches_for_every_output_byte_and_ordinal() {
    let c = Case::new();
    for i in 0..24 {
        let n = 1 + i % 7;
        let (mut scene, mut traffic) = star(n, 1 + (i % 6) as u64, 37, i as u64 * 7103);
        let spec = &mut traffic["scenarios"][0]["workload"][0];
        let rate = [1u64, 1000, 1234, 2417, 4000, 9023][i % 6];
        spec["rps"] = json!(rate);
        spec["start"] = json!("2ms");
        spec["duration"] = json!("28ms");
        scene["actors"][0]["routes"][0]["local_work_ms"] = json!(1 + i % 8);
        if i % 2 == 0 {
            scene["actors"][1]["routes"][0]["local_work_ms"] = json!({"interpolation":"linear","points":[
                {"percentile":"p0","value":1},{"percentile":"p50","value":2},{"percentile":"p100","value":7}
            ]});
        }
        scene["actors"].as_array_mut().unwrap().reverse();
        c.write(&scene, &traffic, NONE, i % 3 == 0);
        let r = c.compare(if i % 4 == 0 { "--yaml" } else { "--json" });
        let arrivals = 28 * rate / 1000;
        let failed = r["failed_requests"].as_u64().unwrap();
        assert_eq!(r["requests"], arrivals);
        assert_eq!(
            r["operations"],
            (arrivals - failed) * (n as u64 + 1) + failed * 2
        );
        assert_eq!(r["operation_ms"], r["occupancy_ms"]);
    }
}

#[test]
fn planner_rejects_unsafe_shortcuts_and_preserves_exact_fallback() {
    let c = Case::new();
    for scenario in 0..13 {
        let (mut scene, mut traffic) = star(2, 4000, 7, 9);
        let first = &mut scene["actors"][0]["connections"][0];
        let mut rules = NONE;
        match scenario {
            0 => first["timeout_ms"] = json!(4),
            1 => first["network_ms"] = json!(1),
            2 => first["retry"] = json!({"max_attempts":2}),
            3 => first["pool"]["queue_capacity"] = json!(1),
            4 => first["pool"]["min_size"] = json!(1),
            5 => scene["actors"][0]["connections"][1]["pool"]["size"] = json!(3999),
            6 => scene["actors"][2]["workers"] = json!(4000),
            7 => scene["actors"][1]["replicas"] = json!(2),
            8 => traffic["scenarios"][0]["workload"][0]["deadline_ms"] = json!(3),
            9 => {
                let calls = &mut traffic["scenarios"][0]["journeys"][0]["calls"];
                calls[0]["id"] = json!("first");
                calls[1]["after"] = json!(["first"]);
            }
            10 => traffic["scenarios"][0]["journeys"][0]["calls"][1]["count"] = json!(2),
            11 => {
                rules = "invariants: [{name: delivered, target: s0.get, metric: failures, max: 0, window: 10ms}]"
            }
            _ => scene["actors"][1]["routes"][0]["response_class"] = json!("5xx"),
        }
        c.write(&scene, &traffic, rules, false);
        let explain = c.cmd(&[
            "run",
            "--validate-only",
            "s",
            "w",
            "i",
            "--explain",
            "--json",
        ]);
        let v: Value = serde_json::from_slice(&explain.stdout).unwrap();
        assert_eq!(
            v[0]["execution"]["summary"], "reference",
            "case {scenario} {v}"
        );
        let forced = c.run("fanout", "--json");
        assert_eq!(forced.status.code(), Some(2));
        let error = serde_json::from_slice::<Value>(&forced.stdout).unwrap();
        assert!(
            error["error"]
                .as_str()
                .unwrap()
                .contains(v[0]["execution"]["reason"].as_str().unwrap())
        );
        let auto = c.run("auto", "--json");
        let reference = c.run("reference", "--json");
        assert_ne!(reference.status.code(), Some(2), "case {scenario}");
        assert_eq!(auto.status, reference.status);
        assert_eq!(auto.stdout, reference.stdout);
        assert_eq!(auto.stderr, reference.stderr);
    }
}

#[test]
fn fanout_keeps_its_transient_bound_when_the_reference_limit_is_higher() {
    let c = Case::new();
    for (work, plan) in [(249, "fanout"), (250, "reference")] {
        let (mut scene, traffic) = star(1, 1, 1, 42);
        // 1,000 arrivals × two routes × work, plus one transient rejection.
        scene["actors"][1]["routes"][0]["local_work_ms"] = json!(work);
        scene["actors"][0]["connections"][0]["timeout_ms"] = json!(251);
        c.write(&scene, &traffic, NONE, false);
        let explain = c.cmd(&[
            "run",
            "--validate-only",
            "s",
            "w",
            "i",
            "--explain",
            "--json",
        ]);
        let v: Value = serde_json::from_slice(&explain.stdout).unwrap();
        assert_eq!(v[0]["execution"]["summary"], plan, "{v}");
    }
}

#[test]
fn recording_and_replay_preserve_summary_and_frame_bytes() {
    let c = Case::new();
    let (scene, mut traffic) = star(3, 3, 9, 92);
    traffic["scenarios"][0]["workload"][0]["rps"] = json!(3890);
    c.write(&scene, &traffic, NONE, true);
    let rejected = c.cmd(&[
        "run",
        "s",
        "w",
        "i",
        "--executor",
        "fanout",
        "--record",
        "rejected",
        "--json",
    ]);
    assert_eq!(rejected.status.code(), Some(2));
    assert!(!c.0.join("rejected").exists());
    let explanation = c.cmd(&[
        "run",
        "--validate-only",
        "s",
        "w",
        "i",
        "--explain",
        "--yaml",
    ]);
    let p: Value = serde_yaml_ng::from_slice(&explanation.stdout).unwrap();
    assert_eq!(
        p[0]["execution"],
        json!({"summary":"fanout","recording":"reference"})
    );
    for fmt in ["--yaml", "--json"] {
        let full = c.run("fanout", fmt);
        let archive = format!("run{fmt}");
        let recorded = c.cmd(&[
            "run",
            "s",
            "w",
            "i",
            "--record",
            &archive,
            "--checkpoint",
            "3ms",
            fmt,
        ]);
        assert_eq!(recorded.status.code(), Some(1));
        assert_eq!(recorded.stdout, full.stdout);
        assert_eq!(c.cmd(&["report", &archive, fmt]).stdout, full.stdout);
        let r: Value = serde_yaml_ng::from_slice(&full.stdout).unwrap();
        for tick in 0..=r[0]["tick_ms"].as_u64().unwrap() {
            let at = format!("{tick}ms");
            let from_zero = c.cmd(&[
                "replay",
                "s",
                "w",
                "i",
                "--scenario",
                "test",
                "--at",
                &at,
                fmt,
            ]);
            let resumed = c.cmd(&["inspect", &archive, "--at", &at, fmt]);
            assert!(from_zero.status.success() && resumed.status.success());
            assert_eq!(resumed.stdout, from_zero.stdout, "at {tick}");
        }
    }
}

#[test]
fn same_leaf_histograms_can_double_the_number_of_parent_timeouts() {
    let c = Case::new();
    for (shift, expected) in [(0, 500), (1, 1000)] {
        let (mut scene, mut traffic) = star(2, 4000, 1000, 42);
        for actor in scene["actors"].as_array_mut().unwrap() {
            actor["routes"][0]["local_work_ms"] = json!(1);
        }
        scene["actors"][0]["routes"][0]["on_disconnect"] = json!("continue");
        let sc = &mut traffic["scenarios"][0];
        sc["workload"][0]["rps"] = json!(1000);
        sc["workload"][0]["deadline_ms"] = json!(5);
        let mut events = vec![];
        for i in (0..1000).step_by(2) {
            for (target, t) in [("s1", i), ("s2", i + shift)] {
                events.push(
                    json!({"at":format!("{t}ms"),"duration":"1ms","target":target,"extra_ms":8}),
                );
            }
        }
        sc["events"] = json!(events);
        c.write(&scene, &traffic, NONE, false);
        let out = c.run("auto", "--json");
        assert_eq!(out.status.code(), Some(1));
        let r: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(r[0]["failed_requests"], expected);
        for route in ["s1.get", "s2.get"] {
            let leaf = &r[0]["routes"][route];
            assert_eq!(leaf["completed"], 1000);
            assert_eq!(leaf["failures"], 0);
            assert_eq!(leaf["p99_ms"], 9);
        }
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "release throughput check")]
fn billion_operation_run_exceeds_the_old_start_limit_and_conserves_work() {
    let c = Case::new();
    let (scene, traffic) = star(100, 1600, 10000, 42);
    c.write(&scene, &traffic, NONE, false);
    let out = c.run("auto", "--json");
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{r}");
    // Independent Rust loop at 990f4e38, reproduced by the full reference engine.
    assert_eq!(r[0]["requests"], 10_000_000);
    assert_eq!(r[0]["failed_requests"], 96_445);
    assert_eq!(r[0]["operations"], 10_000_000u64 * 101 - 96_445 * 99);
    assert_eq!(r[0]["operation_ms"], 1_630_459_334);
    assert_eq!(r[0]["occupancy_ms"], r[0]["operation_ms"]);
}

#[test]
#[ignore = "full billion-start comparison takes several minutes on a local CPU"]
fn full_reference_comparison() {
    let c = Case::new();
    let (scene, traffic) = star(100, 1600, 10000, 42);
    c.write(&scene, &traffic, NONE, false);
    let r = c.compare("--json");
    assert_eq!(r["failed_requests"], 96_445);
    assert_eq!(r["operations"], 1_000_451_945u64);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "release budget check")]
fn crossing_the_start_budget_returns_an_error_without_a_partial_summary() {
    // Every arrival starts one root and one child, including rejections.
    // A single lease admits just one child every 100 ticks, so the summary
    // executor only has to sample 50,000 admissions across five billion roots.
    let c = Case::new();
    let (mut scene, mut traffic) = star(1, 1, 4_999_999, 42);
    scene["actors"][1]["routes"][0]["local_work_ms"] = json!(100);
    scene["actors"][0]["connections"][0]["timeout_ms"] = json!(101);
    c.write(&scene, &traffic, NONE, false);
    let out = c.run("fanout", "--json");
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{r}");
    assert_eq!(r[0]["requests"], 4_999_999_000u64);
    assert_eq!(r[0]["failed_requests"], 4_999_949_000u64);
    assert_eq!(r[0]["operations"], 9_999_998_000u64);
    assert_eq!(r[0]["operation_ms"], 10_000_000);
    assert_eq!(r[0]["occupancy_ms"], r[0]["operation_ms"]);

    // At the second rate, the final batch starts at 9,999,999,998 and
    // overshoots. Both errors must identify the first forbidden start.
    for (rps, tick) in [(1_000_000, 4_999_999), (999_999, 5_000_005)] {
        traffic["scenarios"][0]["workload"][0]["rps"] = json!(rps);
        traffic["scenarios"][0]["duration"] = json!(format!("{}ms", tick + 1));
        c.write(&scene, &traffic, NONE, false);
        let out = c.run("fanout", "--json");
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap(),
            json!({"error":format!("simulation budget exhausted at {tick}ms: starts 10000000000 exceeds 9999999999")})
        );
    }
}
