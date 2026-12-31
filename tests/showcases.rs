mod support;
use serde_json::Value;
use support::invoke;
const SCENE: &str = include_str!("../examples/timeout/scene.yaml");
const PROPOSAL: &str = include_str!("../examples/timeout/proposed.yaml");
const FIX: &str = include_str!("../examples/timeout/fixed.yaml");
const TRAFFIC: &str = include_str!("../examples/timeout/scenarios.yaml");
const CHECKS: &str = include_str!("../examples/timeout/invariants.yaml");
fn run(scene: &str, code: i32) -> Value {
    invoke(
        scene,
        TRAFFIC,
        CHECKS,
        &["run", "--baseline-scene", "examples/timeout/scene.yaml"],
        code,
    )
}
#[test]
fn timeout_regression_and_control_across_every_tested_pattern() {
    let reference = run(SCENE, 0);
    let proposed = run(PROPOSAL, 1);
    let fixed = run(FIX, 0);
    assert_eq!(proposed["requests"], 1000);
    assert_eq!(proposed["failed_requests"], 200);
    assert_eq!(proposed["routes"]["orders.write"]["detached"], 200);
    assert_eq!(proposed["routes"]["orders.write"]["detached_ms"], 400);
    for (report, bad) in [(&reference, false), (&proposed, true), (&fixed, false)] {
        let runs = report["calibration"]["runs"].as_array().unwrap();
        for pattern in ["steady", "random", "bursty"] {
            assert!(runs.iter().filter(|x| x["pattern"] == pattern).count() >= 8);
        }
        for case in runs {
            assert_eq!(case["baseline_failed_requests"], 0);
            assert_eq!(case["recoveries"], 0);
            assert_eq!(case["new_failures"].as_u64().unwrap() > 0, bad, "{case}");
        }
    }
}
#[test]
fn labels_order_and_unrelated_services_cannot_change_failures() {
    let a = run(PROPOSAL, 1);
    let mut s: Value = serde_yaml_ng::from_str(PROPOSAL).unwrap();
    let actors = s["actors"].as_array_mut().unwrap();
    actors[0]["name"] = "renamed".into();
    actors.reverse();
    actors.push(serde_json::json!({"id":"a","name":"z","workers":1,"routes":[{"id":"status","endpoint_name":"status","protocol":"http1","latency_ms":{"p89":8}}]}));
    let b = invoke(
        &s.to_string(),
        &TRAFFIC.replace("api.", "renamed."),
        &CHECKS.replace("api.", "renamed."),
        &["run", "--baseline-scene", "examples/timeout/scene.yaml"],
        1,
    );
    assert_eq!(a["routes"]["api.submit"], b["routes"]["renamed.submit"]);
    assert_eq!(a["routes"]["orders.write"], b["routes"]["orders.write"]);
    for field in [
        "requests",
        "failed_requests",
        "operations",
        "occupancy_ms",
        "operation_ms",
        "peak_live_operations",
    ] {
        assert_eq!(a[field], b[field]);
    }
    let outcomes = |r: &Value| {
        r["calibration"]["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| {
                (
                    &x["pattern"],
                    &x["requests"],
                    &x["new_failures"],
                    &x["recoveries"],
                    &x["first_new_failure"],
                )
            })
            .map(|t| serde_json::to_string(&t).unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(outcomes(&a), outcomes(&b));
}
