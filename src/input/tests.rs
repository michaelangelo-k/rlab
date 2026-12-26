use super::*;

const SCENE: &str = "
actors:
  - type: service
    name: api
    workers: 4
    routes:
      - endpoint_name: get
        protocol: http1
        local_work_ms:
          points: [{percentile: p99.2, value: 2}, {percentile: p100, value: 75}]
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 20
        retry: { max_attempts: 4, backoff: exponential, initial_delay_ms: 3, max_delay_ms: 10 }
        pool: { size: 2 }
  - type: postgres
    name: data
    workers: 3
    max_connections: 20
    operations:
      - {operation_name: read, protocol: postgres_simple, local_work_ms: 2}
";

const REQUESTS: &str = "
scenarios:
  - name: peek
    duration: 2s
    workload:
      - journey: load
        rps: {window: 100ms, points: [{percentile: p50, value: 100}, {percentile: p100, value: 500}]}
    journeys:
      - alias: load
        entry: api.get
        calls: [{target: data.read, count: 2}]
    events:
      - {target: api, at: 1s, duration: 500ms, workers: 2}
      - {target: api, at: 0s, duration: 1s, extra_ms: 1}
";

#[test]
fn resolve_forward_references_and_half_open_intervals() {
    let model = parse(SCENE, REQUESTS).unwrap();
    let test = &model.scenarios[0];
    let stream = &test.workload[0];
    let call = &test.calls[stream.entry][0];
    assert_eq!(model.routes[call.target].name, "data.read");
    assert_eq!(call.count, 2);
    assert_eq!(test.events[0].effect, Effect::ExtraMs(1));
    assert_eq!(test.events[1].start_ms, 1000);
    assert_eq!(test.events[1].end_ms, 1500);
    assert_eq!(stream.window_ms, 100);
    assert_eq!(stream.rps.sample((1 << 63) - 1), 100);
    assert_eq!(stream.rps.sample(1 << 63), 500);
    let latency = &model.routes[stream.entry].latency;
    let first_tail = (992 * (1u128 << 64)).div_ceil(1000) as u64;
    assert_eq!(latency.sample(first_tail - 1), 2);
    assert_eq!(latency.sample(first_tail), 75);
    assert_eq!(latency.sample(u64::MAX), 75);
}

#[test]
fn capped_retry_delays_are_one_based_and_include_jitter_endpoints() {
    for (policy, expected) in [
        ("fixed", [3, 3, 3]),
        ("linear", [3, 6, 9]),
        ("exponential", [3, 6, 10]),
    ] {
        let scene = SCENE.replace("exponential", policy);
        let retry = parse(&scene, REQUESTS).unwrap().actors[0].connections[0].retry;
        assert_eq!([1, 2, 3].map(|i| retry.delay_ms(i, 0)), expected);
    }
    let scene = SCENE.replace("backoff:", "jitter: full, backoff:");
    let retry = parse(&scene, REQUESTS).unwrap().actors[0].connections[0].retry;
    assert_eq!(retry.delay_ms(3, 0), 0);
    assert_eq!(retry.delay_ms(3, 1 << 63), 5);
    assert_eq!(retry.delay_ms(3, u64::MAX), 10);
}

#[test]
fn reject_invalid_scenes_before_world_construction() {
    for (from, to, reason) in [
        ("max_connections: 20", "", "missing field `max_connections`"),
        ("workers: 4", "workers: 0", "nonzero"),
        ("name: api", "name: data", "duplicate actor"),
        ("size: 2", "size: 2, size: 3", "duplicate"),
        ("size: 2", "size: 2, eviction: oldest", "unknown field"),
        (
            "    routes:",
            "    routes:\n      - {endpoint_name: get, protocol: http1, local_work_ms: 5}",
            "duplicate endpoint get",
        ),
        ("postgres_simple", "http3", "http3"),
        ("postgres_simple", "http1", "require postgres_simple"),
        ("p99.2, value: 2", "p99.2, value: 80", "nondecreasing"),
        (
            "{percentile: p100",
            "{percentile: p99.20, value: 2}, {percentile: p100",
            "distinct",
        ),
        ("p100", "p99.7", "requires p100"),
        ("p100", "p101", "invalid percentile"),
        ("p100", "p99.99999", "invalid percentile"),
        ("timeout_ms: 20", "timeout_ms: 0", "timeout_ms"),
        ("size: 2", "size: 0", "pool.size"),
        ("max_attempts: 4", "max_attempts: 0", "retry.max_attempts"),
    ] {
        let err = parse(&SCENE.replacen(from, to, 1), REQUESTS).unwrap_err();
        assert!(err.contains(reason), "{to}: {err}");
    }
}

#[test]
fn reject_invalid_workloads_and_unresolved_references() {
    for (from, to, reason) in [
        ("2s", "0s", "duration"),
        ("2s", "2sec", "invalid duration"),
        ("2s", "18446744073709551615m", "invalid duration"),
        ("100ms", "0ms", "window"),
        (
            "1s, duration: 500ms",
            "999ms, duration: 500ms",
            "overlapping",
        ),
        ("duration: 500ms", "duration: 3s", "inside the scenario"),
        (
            "workers: 2",
            "unavailable_replicas: 2",
            "unavailable_replicas",
        ),
        ("workers: 2", "workers: 2, extra_ms: 1", "exactly one"),
        ("journey: load", "journey: typo", "unknown route"),
        ("api.get", "data.read", "service route"),
        ("data.read", "data.write", "unknown route"),
        ("data.read", "api.get", "requires a connection"),
        ("count: 2", "count: 0", "count"),
        ("count: 2", "probability_ppm: 1000001", "probability_ppm"),
    ] {
        let err = parse(SCENE, &REQUESTS.replace(from, to)).unwrap_err();
        assert!(err.contains(reason), "{to}: {err}");
    }
}

#[test]
fn route_cycles_are_different_from_replica_self_calls() {
    let scene = SCENE
        .replace(
            "    connections:",
            "    connections:\n      - {target: api, protocol: http1, timeout_ms: 100, pool: {size: 10} }",
        )
        .replace("    routes:", "    routes:\n      - {endpoint_name: extra, protocol: http1, local_work_ms: 2}");
    parse(&scene, &REQUESTS.replace("data.read", "api.extra")).unwrap();
    let err = parse(&scene, &REQUESTS.replace("data.read", "api.get")).unwrap_err();
    assert!(err.contains("cycle"));
}

#[test]
fn linear_latency_maps_every_rank_to_the_first_tick_covering_it() {
    let profile = "
interpolation: linear
points:
  - {percentile: p100, value: 9}
  - {percentile: p50, value: 2}
  - {percentile: p0, value: 2}
  - {percentile: p90, value: 5}";
    let d = decode::<timing::Latency>(profile)
        .unwrap()
        .compile(DAY)
        .unwrap();
    assert_eq!((d.min(), d.max()), (2, 9));
    let mut at = [0u64; 10];
    for k in 0..MILLION {
        let draw = ((u128::from(k) << 64).div_ceil(u128::from(MILLION))) as u64;
        at[d.sample(draw) as usize] += 1;
    }
    // Half are exactly 2. Split the next 400k over ticks 3/4/5.
    // The final 100k split evenly across 6/7/8/9.
    assert_eq!(
        at,
        [
            0, 0, 500_000, 133_333, 133_333, 133_334, 25_000, 25_000, 25_000, 25_000
        ]
    );
    let extreme = decode::<timing::Latency>(
        "{interpolation: linear, points: [{percentile: p0, value: 0}, {percentile: p100, value: 86400000}]}",
    ).unwrap().compile(DAY).unwrap();
    assert_eq!(extreme.sample(0), 87);
    assert_eq!(extreme.sample(1 << 63), 43_200_087);
    assert_eq!(extreme.sample(u64::MAX), DAY);
}

#[test]
fn interpolation_requires_both_bounds_and_a_monotone_curve() {
    for (profile, reason) in [
        (
            "{interpolation: linear, points: [{percentile: p100, value: 3}]}",
            "p0",
        ),
        (
            "{interpolation: linear, points: [{percentile: p0, value: 0}]}",
            "p100",
        ),
        (
            "{interpolation: linear, points: [{percentile: p0, value: 3}, {percentile: p100, value: 2}]}",
            "nondecreasing",
        ),
        (
            "{interpolation: linear, points: [{percentile: p0, value: 0}, {percentile: p0.0, value: 1}, {percentile: p100, value: 3}]}",
            "distinct",
        ),
        (
            "{points: [{percentile: p0, value: 2}, {percentile: p100, value: 3}]}",
            "invalid percentile",
        ),
        (
            "{interpolation: normal, points: [{percentile: p100, value: 3}]}",
            "interpolation",
        ),
    ] {
        let scene = SCENE.replace("local_work_ms: 2", &format!("local_work_ms: {profile}"));
        let err = parse(&scene, REQUESTS).unwrap_err();
        assert!(
            err.contains("local_work_ms") && err.contains(reason),
            "{profile}: {err}"
        );
    }
}
