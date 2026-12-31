use serde_json::{Value, json};
use std::process::Command;

fn run(scene: Value, old: Value, scenario: Value, target: &str, min: &str) -> Value {
    let rules = json!({"invariants":[{"name":"availability","target":target,"metric":"success_rate","window":scenario["duration"],"min":min}]});
    run_rules(scene, old, scenario, rules)
}
fn run_rules(scene: Value, old: Value, scenario: Value, rules: Value) -> Value {
    let dir = std::env::temp_dir().join(format!(
        "rlab-paired-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, d) in [
        ("after", scene),
        ("before", old),
        ("scenarios", json!({"scenarios":[scenario]})),
        ("rules", rules),
    ] {
        std::fs::write(dir.join(name), d.to_string()).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .current_dir(&dir)
        .args([
            "run",
            "after",
            "scenarios",
            "rules",
            "--baseline-scene",
            "before",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        matches!(out.status.code(), Some(0 | 1 | 3)),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    report[0].clone()
}

fn leaf(name: &str, workers: usize, q: usize, times: [u64; 3]) -> Value {
    json!({"actors":[{"id":"shop","name":name,"workers":workers,"queue":{"capacity":q},
        "routes":(["image","ping","checkout"].iter().zip(times).map(|(r,t)|json!({"id":r,"endpoint_name":r,"protocol":"http1","latency_ms":{"p0":t,"p100":t}})).collect::<Vec<_>>())}]})
}
fn burst() -> Value {
    json!({"name":"peak","duration":"2ms","workload":[
      {"id":"a","journey":"api.ping","rps":1000,"duration":"1ms","timeout_ms":10},
      {"id":"b","journey":"api.image","rps":1000,"duration":"1ms","timeout_ms":10},
      {"id":"c","journey":"api.checkout","rps":1000,"start":"1ms","timeout_ms":10}]})
}

#[test]
fn same_physical_race_under_every_spelling_and_file_order() {
    let mut traffic = burst();
    for perm in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let original = burst();
        traffic["workload"] = json!(perm.map(|i: usize| original["workload"][i].clone()));
        let r = run(
            leaf("api", 1, 1, [2, 1, 1]),
            leaf("shop_before", 1, 1, [1, 1, 1]),
            traffic.clone(),
            "api.checkout",
            "100%",
        );
        assert_eq!(r["paired"]["checks"][0]["status"], "regression", "{r}");
        assert_eq!(r["routes"]["api.checkout"]["reasons"]["queue_full"], 1);
    }
}

#[test]
fn rule_order_does_not_select_which_witness_to_record() {
    let mut rules = json!({"invariants":[{"name":"a","target":"api.checkout","metric":"success_rate","window":"2ms","min":"99%"},{"name":"b","target":"api.checkout","metric":"success_rate","window":"2ms","min":"100%"}]});
    let compare = |rules| {
        run_rules(
            leaf("api", 1, 1, [2, 1, 1]),
            leaf("shop_before", 1, 1, [1; 3]),
            burst(),
            rules,
        )
    };
    let first = compare(rules.clone());
    rules["invariants"].as_array_mut().unwrap().reverse();
    assert_eq!(first, compare(rules));
}

#[test]
fn the_replayed_example_survives_every_checkpoint_spacing() {
    let dir = std::env::temp_dir().join(format!("rlab-witness-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rules = json!({"invariants":[{"name":"availability","target":"api.checkout","metric":"success_rate","window":"2ms","min":"100%"}]});
    for (name, data) in [
        ("after", leaf("api", 1, 1, [2, 1, 1])),
        ("before", leaf("old", 1, 1, [1; 3])),
        ("scenarios", json!({"scenarios":[burst()]})),
        ("rules", rules),
    ] {
        std::fs::write(dir.join(name), data.to_string()).unwrap();
    }
    let cli = |args: &[&str], code: i32| {
        let out = Command::new(env!("CARGO_BIN_EXE_rlab"))
            .current_dir(&dir)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(code),
            "{} {}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let expected = cli(
        &[
            "run",
            "after",
            "scenarios",
            "rules",
            "--baseline-scene",
            "before",
        ],
        1,
    );
    for interval in ["1ms", "2ms", "10ms"] {
        let r = cli(
            &[
                "run",
                "after",
                "scenarios",
                "rules",
                "--baseline-scene",
                "before",
                "--record",
                interval,
                "--checkpoint",
                interval,
            ],
            1,
        );
        assert_eq!(expected, r);
        assert_eq!(cli(&["report", interval], 0), r);
        for t in ["0", "0.1", "0.999999", "1", "1.000001", "1.9"] {
            let at = format!("{t}ms");
            assert_eq!(
                cli(&["inspect", interval, "--at", &at], 0),
                cli(
                    &[
                        "replay",
                        "after",
                        "scenarios",
                        "rules",
                        "--baseline-scene",
                        "before",
                        "--scenario",
                        "peak",
                        "--at",
                        &at
                    ],
                    0
                )
            );
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn rpc(method: &str, params: Value) -> Value {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .args(["api", "--stdio"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn measured_baseline_cannot_be_executed_without_a_fit() {
    let mut old = leaf("api", 3, 1, [1; 3]);
    let route = old["actors"][0]["routes"][2].as_object_mut().unwrap();
    route.remove("latency_ms");
    route.insert("latency_ms".to_owned(), json!(8));
    let input = json!({"scene":leaf("api",3,1,[1,1,4]),"baseline_scene":old,
        "scenarios":{"scenarios":[burst()]},"invariants":{"invariants":[]}});
    for method in ["model.validate", "experiment.run", "experiment.plan"] {
        let r = rpc(method, input.clone());
        assert!(
            r["error"]["message"]
                .as_str()
                .is_some_and(|s| s.contains("latency_ms")),
            "{r}"
        );
    }
}

#[test]
fn duplicated_questions_share_one_witness() {
    let rules = (0..18).map(|i|json!({"name":format!("check{i}"),"target":"api.checkout","metric":"success_rate","window":"2ms","min":"100%"})).collect::<Vec<_>>();
    let r = run_rules(
        leaf("api", 1, 1, [2, 1, 1]),
        leaf("api", 1, 1, [1; 3]),
        burst(),
        json!({"invariants":rules}),
    );
    let a = &r["paired"];
    assert_eq!(a["executions"], 24);

    let checks = a["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 18);
    assert!(
        checks
            .iter()
            .all(|c| c["status"] == "regression" && c["witness"] == a["selected"])
    );
}

#[test]
fn failed_requests_are_joined_before_counting_recoveries() {
    // Latencies swap. Under steady traffic every request changes outcome
    // but the total number of failures stays exactly the same.
    let s = json!({"name":"swap","duration":"1s","workload":[
      {"id":"a","journey":"api.image","rps":100,"timeout_ms":2},
      {"id":"b","journey":"api.checkout","rps":100,"timeout_ms":2}]});
    let report = run(
        leaf("api", 100, 0, [1, 1, 3]),
        leaf("old", 100, 0, [3, 1, 1]),
        s,
        "api.checkout",
        "100%",
    );
    let r = &report["calibration"]["runs"][0];
    assert_eq!(r["net_failures"], 0);
    assert_eq!(r["new_failures"], 100);
    assert_eq!(r["recoveries"], 100);
    assert_ne!(r["first_new_failure"], r["first_recovery"]);
    assert_eq!(report["paired"]["checks"][0]["regressions"], 24);
    assert_eq!(report["paired"]["checks"][0]["witness"], r["id"]);
}

#[test]
fn evidence_survives_a_sparse_window_and_a_worsening_failure() {
    let scenario = json!({"name":"mixed","duration":"20ms","workload":[
        {"id":"first","journey":"api.checkout","rps":1000,"duration":"1ms"},
        {"id":"next","journey":"api.checkout","rps":1000,"start":"10ms"}]});
    let rules = json!({"invariants":[{"name":"fast","target":"api.checkout","metric":"latency","percentile":100,"max":"1ms","window":"10ms","min_samples":2}]});
    let run = |t| {
        run_rules(
            leaf("api", 100, 0, [1, 1, 3]),
            leaf("before", 100, 0, [1, 1, t]),
            scenario.clone(),
            rules.clone(),
        )
    };
    let report = run(1);
    let c = &report["paired"]["checks"][0];
    assert_eq!(c["status"], "regression");
    assert_eq!(c["before"]["latency_ms"], 1);
    assert_eq!(c["after"]["latency_ms"], 3);
    assert_eq!(c["after"]["start_ms"], 10);
    assert!(c["insufficient_runs"].as_u64().unwrap() > 0);
    assert!(!report["insufficient"].as_array().unwrap().is_empty());
    let worse = run(2);
    let c = &worse["paired"]["checks"][0];
    assert_eq!(c["regressions"], 0);
    assert_eq!(c["worsened_runs"], 24);
    assert_eq!(c["status"], "inconclusive");
}

#[test]
fn unchanged_live_system_excludes_regressions_even_with_unused_service() {
    let mut scene = leaf("api", 4, 0, [1; 3]);
    scene["actors"].as_array_mut().unwrap().push(json!({
        "name":"aux","id":"other","workers":5,
        "routes":[{"id":"idle","endpoint_name":"idle","protocol":"http1","latency_ms":{"p99":80}}]}));
    let s = json!({"name":"control","duration":"1s","workload":[
        {"id":"stream","journey":"api.checkout","rps":100}]});
    let report = run(
        scene,
        leaf("old", 4, 0, [1; 3]),
        s.clone(),
        "api.checkout",
        "100%",
    );
    let c = &report["paired"]["checks"][0];
    assert_eq!(c["method"], "identical_behavior");
    assert_eq!(c["status"], "excluded");
    for r in report["calibration"]["runs"].as_array().unwrap() {
        assert_eq!(r["new_failures"], 0);
        assert_eq!(r["recoveries"], 0);
    }
    let bound = &report["paired"]["worker_bounds"]["api"];
    assert_eq!(bound["maximum_hold_ms"], 1);
    assert_eq!(bound["maximum_arrivals"], 1);
    assert_eq!(bound["guaranteed_free_workers"], 3);
    let changed = run(
        leaf("api", 3, 0, [1; 3]),
        leaf("old", 4, 0, [1; 3]),
        s,
        "api.checkout",
        "100%",
    );
    assert_eq!(
        changed["paired"]["checks"][0]["status"],
        "no_regression_observed"
    );
}

#[test]
fn original_and_proposal_receive_the_same_outage() {
    let mut scenario = json!({"name":"control","duration":"1s","workload":[
        {"id":"stream","journey":"api.checkout","rps":1000,"timeout_ms":2}],
        "events":[{"target":"api","at":"0ms","duration":"500ms","extra_ms":2}]});
    let compare = |s| {
        run(
            leaf("api", 32, 0, [1; 3]),
            leaf("before", 32, 0, [1; 3]),
            s,
            "api.checkout",
            "100%",
        )
    };
    let expected = compare(scenario.clone());
    let r = &expected["calibration"]["runs"][0];
    assert_eq!(r["baseline_failed_requests"], 500);
    assert_eq!(r["failed_requests"], 500);
    assert_eq!(r["new_failures"], 0);
    assert_eq!(expected["paired"]["checks"][0]["status"], "excluded");
    scenario["events"] = json!([{"target":"api","at":"200ms","duration":"300ms","extra_ms":2},{"target":"api","at":"0ms","duration":"200ms","extra_ms":2}]);
    assert_eq!(compare(scenario), expected);
}

#[test]
fn the_same_capacity_event_can_be_a_noop_on_one_side_only() {
    let scenario = json!({"name":"workers","duration":"1s",
        "workload":[{"id":"stream","journey":"api.checkout","rps":1000}],
        "events":[{"target":"api","at":"0ms","duration":"500ms","workers":2}]});
    let report = run(
        leaf("api", 3, 0, [1; 3]),
        leaf("old", 2, 0, [1; 3]),
        scenario,
        "api.checkout",
        "100%",
    );
    assert_eq!(report["calibration"]["runs"][0]["net_failures"], 0);
}

#[test]
fn the_launch_window_remains_identical_when_deployments_drain_at_different_times() {
    let scenario = json!({"name":"drain","duration":"100ms","workload":[
        {"id":"a","journey":"api.checkout","rps":1000}]});
    for (window, end) in [("100ms", 100), ("1s", 1000)] {
        let rules = json!({"invariants":[{"name":"fast","target":"api.checkout","metric":"latency",
            "window":window,"percentile":99,"max":"101ms"}]});
        let r = run_rules(
            leaf("api", 256, 0, [1, 1, 102]),
            leaf("old", 256, 0, [1, 1, 101]),
            scenario.clone(),
            rules,
        );
        let c = &r["paired"]["checks"][0];
        assert_eq!(c["regressions"], 24);
        assert_eq!(c["insufficient_runs"], 0);
        assert_eq!(c["before"]["end_ms"], end);
        assert_eq!(c["after"]["end_ms"], end);
        assert_eq!(r["paired"]["comparison"][0]["change"], "introduced");
        assert_eq!(r["violations"]["user.fast api.checkout"]["first_ms"], 201);
        assert_eq!(
            r["violations"]["user.fast api.checkout"]["window_end_ms"],
            end
        );
    }
}

fn profile_case(profile: Value, extra: bool) -> Value {
    let mut baseline = leaf("api", 100, 0, [1; 3]);
    let mut scenario = json!({"name":"live","duration":"1s","workload":[{"id":"a","journey":"api.checkout","rps":100}]});
    if extra {
        baseline["actors"].as_array_mut().unwrap().push(json!({"name":"other","id":"other","workers":100,
           "routes":[{"id":"get","endpoint_name":"get","protocol":"http1","latency_ms":{"p99.9995":1}}]}));
        scenario["workload"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"b","journey":"other.get","rps":100}));
    }
    let mut change = baseline.clone();
    change["actors"][0]["routes"][2]["latency_ms"] = profile;
    let rules = json!({"invariants":[{"name":"fast","target":"api.checkout","metric":"latency","percentile":99,"max":"3ms","window":"1s"}]});
    run_rules(change, baseline, scenario, rules)
}

#[test]
fn variable_proposal_branches_even_when_the_original_was_fixed() {
    let r = profile_case(json!({"p0":0,"p100":10}), false);
    assert_eq!(r["paired"]["checks"][0]["regressions"], 24);
    let models = r["calibration"]["models"].as_array().unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0]["pairing_id"], models[1]["pairing_id"]);
    assert_ne!(models[0]["fit_id"], models[1]["fit_id"]);
    assert_eq!(models[0]["checks"], models[1]["checks"]);
    assert_eq!(r["calibration"]["work"]["calibration_passes"], 0);
}

#[test]
fn a_new_rare_rank_needs_support() {
    let r = profile_case(json!({"p99.9995":1}), false);
    assert_eq!(r["calibration"]["classification"], "insufficient_evidence");
    assert!(r["insufficient"].to_string().contains("200000"));
    assert_eq!(r["paired"]["checks"][0]["status"], "inconclusive");
}

#[test]
fn unsupported_disconnected_traffic_cannot_hide_a_witness() {
    let r = profile_case(json!({"p0":4,"p100":4}), true);
    assert_eq!(r["paired"]["checks"][0]["regressions"], 24);
    assert_eq!(r["paired"]["checks"][0]["status"], "regression");
    assert!(r["insufficient"].to_string().contains("other.get"));
}

#[test]
fn an_unfit_stream_cannot_change_an_independent_identity_proof() {
    let r = profile_case(json!({"p0":1,"p100":1}), true);
    assert_eq!(r["paired"]["checks"][0]["status"], "excluded");
    assert_eq!(r["calibration"]["omitted_routes"], json!(["other.get"]));
    assert_eq!(r["requests"], 100);
    assert_eq!(r["routes"]["other.get"]["attempts"], 0);
}

#[test]
fn sharing_workers_prevents_dropping_an_unfit_stream() {
    let mut scene = leaf("api", 100, 0, [1; 3]);
    scene["actors"][0]["routes"][0]["latency_ms"] = json!({"p99.9995":1});
    let traffic = json!({"name":"live","duration":"1s","workload":[
      {"id":"a","journey":"api.checkout","rps":100},
      {"id":"b","journey":"api.image","rps":100}
    ]});
    let r = run(scene.clone(), scene, traffic, "api.checkout", "100%");
    assert_eq!(r["calibration"]["classification"], "insufficient_evidence");
    assert_eq!(r["calibration"]["runs"], json!([]));
}

#[test]
fn staggered_siblings_expose_the_same_median_regression_under_split_calls() {
    let baseline = json!({"actors":[
        {"id":"api","name":"api","workers":400,
         "routes":[{"id":"get","endpoint_name":"get","protocol":"http1","latency_ms":{"p0":10,"p100":10}}],
         "connections":[{"target":"data","protocol":"http1","timeout_ms":500,"pool":{"size":400}}]},
        {"id":"data","name":"data","workers":400,"queue":{"capacity":128},
         "routes":[{"id":"get","endpoint_name":"get","protocol":"http1","latency_ms":{"p0":1,"p100":1}}]}
    ]});
    let mut changed = baseline.clone();
    changed["actors"][1]["routes"][0]["latency_ms"] = json!({"p0":1,"p100":8});
    let rules = json!({"invariants":[{"name":"speed","target":"api.get","metric":"latency","percentile":50,"max":"19ms","window":"1s"}]});
    let mut scenario = json!({"name":"live","duration":"1s","workload":[{"id":"calls","journey":"api.get","rps":2000}],
        "events":[{"at":"0ms","duration":"1s","target":"data","extra_ms":3.9}],
        "journeys":[{"entry":"api.get","calls":[]}]});
    // Under sequential dispatch the parent contributes 9 ms. With linear
    // interpolation, the larger sibling has median 1+7*0.75 ms when
    // staggered. Including the slowdown gives 19.15 ms vs 17.4 ms aligned.
    for calls in [
        json!([{"id":"fetch","target":"data.get"},{"id":"fetch2","target":"data.get"}]),
        json!([{"id":"c","target":"data.get"},{"id":"a","target":"data.get"}]),
        json!([{"id":"fetch","count":2,"target":"data.get"}]),
    ] {
        scenario["journeys"][0]["calls"] = calls;
        let result = run_rules(
            changed.clone(),
            baseline.clone(),
            scenario.clone(),
            rules.clone(),
        );
        let study = &result["calibration"];
        assert_eq!(result["paired"]["checks"][0]["regressions"], 24);
        for case in study["runs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["violations"]["user.speed api.get"].is_object())
        {
            let model = &study["models"][case["model"].as_u64().unwrap() as usize];
            assert_eq!(model["proposed_correlation"], "staggered");
            assert_eq!(model["proposed_curve"], "linear");
        }
    }
}

#[test]
fn varying_an_intermediate_response_does_not_redraw_its_unchanged_leaf() {
    let actor = |name: &str, low: u32, high: u32| {
        json!({"id":name,"name":name,"workers":400,
        "routes":[{"id":"get","endpoint_name":"get","protocol":"http1","latency_ms":{"p0":low,"p100":high}}]})
    };
    let mut baseline = json!({"actors":[actor("api",20,24),actor("mid",10,10),actor("data",1,8)]});
    for (i, dst) in ["mid", "data"].into_iter().enumerate() {
        baseline["actors"][i]["connections"] =
            json!([{"target":dst,"protocol":"http1","timeout_ms":100,"pool":{"size":400}}]);
    }
    let scenario = json!({"name":"live","duration":"1s","workload":[{"id":"b","journey":"api.get","rps":50}],
        "journeys":[{"entry":"api.get","calls":[{"id":"middle","target":"mid.get"}]},
                    {"entry":"mid.get","calls":[{"id":"leaf","target":"data.get"}]}]});
    let rules = json!({"invariants":[{"name":"median","target":"data.get","metric":"latency","percentile":50,"max":"4.5ms","window":"20ms"}]});
    // A one-ps increase can move a launch across a window boundary.
    // It cannot make a 1–8 ms response jump by half its range.
    for low in [10.0, 10.000000001] {
        let mut changed = baseline.clone();
        changed["actors"][1]["routes"][0]["latency_ms"] = json!({"p0":low,"p100":10.000000001});
        let mut timed = scenario.clone();
        timed["events"] = json!([{"target":"data","at":"9.44ms","duration":"0.01ms","extra_ms":8}]);
        let maximum = json!({"invariants":[{"name":"maximum","target":"data.get","metric":"latency","percentile":100,"max":"8ms","window":"1s"}]});
        // Freezing the same waiting and join costs makes dispatch
        // monotone. An extra picosecond cannot advance the 9.502 ms
        // launch into the earlier [9.44, 9.45) ms disturbance.
        for (case, rule) in [(scenario.clone(), rules.clone()), (timed, maximum)] {
            let r = run_rules(changed.clone(), baseline.clone(), case, rule);
            let check = &r["paired"]["checks"][0];
            assert!(check["observed_runs"].as_u64().unwrap() > 0);
            assert_eq!(check["regressions"], 0);
            assert_eq!(check["recovered_runs"], 0);
        }
    }
}
