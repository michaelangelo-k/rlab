//! Exercise automatic execution planning and matched reporting at the public boundary.
#[path = "support/star.rs"]
mod fixture;
mod support;
use serde_json::{Value, json};
use support::invoke;
const RULES: &str = "invariants: []";
fn config(s: &Value, w: &Value) -> Value {
    invoke(
        &s.to_string(),
        &w.to_string(),
        RULES,
        &["run", "--validate-only", "--explain"],
        0,
    )
}
#[test]
fn automatic_planner_rejects_unsafe_shortcuts() {
    let (s, w) = fixture::star(3, 8000, 4);
    assert_eq!(config(&s, &w)["execution"]["summary"], "fanout");
    for (path, value) in [
        ("/actors/1/replicas", json!(2)),
        ("/actors/1/queue", json!({"capacity":1})),
        ("/actors/0/connections/0/network_ms", json!(0.01)),
        ("/actors/0/connections/0/retry", json!({"max_attempts":2})),
    ] {
        let mut scene = s.clone();
        let (parent, field) = path.rsplit_once('/').unwrap();
        scene.pointer_mut(parent).unwrap()[field] = value;
        assert_eq!(
            config(&scene, &w)["execution"]["summary"],
            "reference",
            "{path}"
        );
    }
    let report = invoke(&s.to_string(), &w.to_string(), RULES, &["run"], 0);
    assert_eq!(report["requests"], 4000);
    assert_eq!(report["operations"], 16_000);
    assert_eq!(report["operation_ms"], 16_000);
    assert_eq!(report["occupancy_ms"], 16_000);
    assert_eq!(report["peak_live_operations"], 4000);
}
#[test]
fn same_leaf_histograms_can_double_the_number_of_parent_timeouts() {
    // Two independent 1ms calls per request. A 2ms disturbance on both
    // leaves costs 10 parent timeouts if aligned and 20 if staggered.
    let (mut s, mut w) = fixture::star(2, 8000, 50);
    let load = &mut w["scenarios"][0]["workload"][0];
    load["rps"] = json!(1000);
    load["timeout_ms"] = json!(2);
    for c in s["actors"][0]["connections"].as_array_mut().unwrap() {
        c["timeout_ms"] = json!(2);
    }
    for (when, lost) in [("0ms", 10), ("10ms", 20)] {
        w["scenarios"][0]["events"] = json!([{"target":"s1","at":"0ms","duration":"10ms","extra_ms":2},{"target":"s2","at":when,"duration":"10ms","extra_ms":2}]);
        assert_eq!(config(&s, &w)["execution"]["summary"], "reference");
        let report = invoke(&s.to_string(), &w.to_string(), RULES, &["run"], 1);
        assert_eq!(report["requests"], 50);
        assert_eq!(report["failed_requests"], lost);
    }
}
#[test]
fn obsolete_execution_controls_are_rejected() {
    let (s, w) = fixture::star(1, 8000, 2);
    for flag in ["--seed", "--executor", "--trials", "--mode"] {
        let err = invoke(
            &s.to_string(),
            &w.to_string(),
            RULES,
            &["run", flag, "1"],
            2,
        );
        assert!(err["error"].as_str().unwrap().contains(flag));
    }
}
