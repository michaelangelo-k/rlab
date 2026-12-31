//! Exercise the public contract against independent timing predictions.
mod support;
use support::invoke;
const RULES: &str = "invariants: []";
const ROUTE: &str = "actors:
  - id: api
    name: api
    workers: 20
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p89: 1.75}}]";
const TRAFFIC: &str = "scenarios:
  - name: live
    duration: 1s
    workload: [{id: calls, journey: api.get, rps: 1000}]";

#[test]
fn sparse_rank_and_disconnected_actor_need_no_user_calibration() {
    let extra = format!(
        "{ROUTE}
  - id: a
    name: spare
    workers: 100
    routes: [{{id: unused, endpoint_name: idle, protocol: http1, latency_ms: {{p0: 555.5}}}}]"
    );
    let original = invoke(ROUTE, TRAFFIC, RULES, &["run"], 0);
    let joined = invoke(&extra, TRAFFIC, RULES, &["run"], 0);
    assert_eq!(original["calibration"], joined["calibration"]);
    assert_eq!(original["requests"], 1000);
    assert_eq!(original["routes"]["api.get"], joined["routes"]["api.get"]);
    invoke(&extra, TRAFFIC, RULES, &["run", "--validate-only"], 0);
    invoke(
        &extra.replace("p89: 1.75", "p89: 1.75, p89.0: 3"),
        TRAFFIC,
        RULES,
        &["run", "--validate-only"],
        2,
    );
}

#[test]
fn different_client_timeouts_expose_different_bounds_without_capping_the_receiver() {
    let scene = ROUTE.replace("p89: 1.75", "p89: 1.75, p98: 2");
    let traffic = TRAFFIC.replace(
        "rps: 1000}",
        "rps: 1000, timeout_ms: 2.05}, {id: second, journey: api.get, rps: 1000, timeout_ms: 5}",
    );
    let r = invoke(&scene, &traffic, RULES, &["run"], 1);
    let bounds = &r["calibration"]["timeout_bounds"];
    assert_eq!(bounds[0]["timeout_ms"], 2.05);
    assert_eq!(bounds[1]["timeout_ms"], 5);
    for b in bounds.as_array().unwrap() {
        assert_eq!(b["response_at_or_after_ppm"], serde_json::json!([0, 20000]));
    }
    assert!(
        r["calibration"]["models"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["checks"]["api.get"]["upper_ms"] == 4)
    );
    assert!(r["insufficient"].to_string().contains("censored"));
}

#[test]
fn redundant_knots_on_fixed_responses_cannot_trigger_another_fit() {
    let scene = ROUTE
        .replace("workers: 20", "workers: 1")
        .replace("p89: 1.75", "p0: 1, p100: 1");
    let traffic = TRAFFIC.replace("1s", "100ms");
    let plain = invoke(&scene, &traffic, RULES, &["run"], 0);
    let extra = invoke(
        &scene.replace("p0: 1", "p0: 1, p50: 1"),
        &traffic,
        RULES,
        &["run"],
        0,
    );
    assert_eq!(plain, extra);
}
