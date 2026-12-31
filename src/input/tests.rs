use super::*;

const SCENE: &str = "
actors:
  - id: api
    name: api
    workers: 4
    routes:
      - id: get
        endpoint_name: get
        protocol: http1
        latency_ms: {p0: 2, p99.2: 2, p100: 75}
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 20
        retry: { max_attempts: 4, backoff: exponential, initial_delay_ms: 3, max_delay_ms: 10 }
        pool: { size: 2 }
  - id: data
    name: data
    workers: 3
    max_connections: 20
    operations:
      - {id: read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 2, p100: 2}}
";

const REQUESTS: &str = "
scenarios:
  - name: peek
    duration: 2s
    workload:
      - id: w0001
        journey: load
        rps: {window: 100ms, points: [{percentile: p50, value: 100}, {percentile: p100, value: 500}]}
    journeys:
      - alias: load
        entry: api.get
        calls: [{id: c0001, target: data.read, count: 2}]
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
    assert_eq!(test.events[0].effect, Effect::ExtraPs(MS));
    assert_eq!(test.events[1].start_ps, SECOND);
    assert_eq!(test.events[1].end_ps, 1500 * MS);
    assert_eq!(stream.window_ps, 100 * MS);
    assert_eq!(stream.rps.sample((1 << 63) - 1), 100);
    assert_eq!(stream.rps.sample(1 << 63), 500);
    let latency = &model.routes[stream.entry].latency;
    let first_tail = (992 * (1u128 << 64)).div_ceil(1000) as u64;
    assert_eq!(latency.sample(first_tail - 1), 2 * MS);
    assert!(latency.sample(first_tail) >= 2 * MS);
    assert_eq!(latency.sample(u64::MAX), 75 * MS);
}

#[test]
fn shared_ids_own_reused_actor_and_route_names_in_the_baseline() {
    let before = format!(
        "{}
  - id: aaa
    name: api
    workers: 4
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 99, p100: 99}}}}]",
        SCENE
            .replace("name: api", "name: old")
            .replace("endpoint_name: get", "endpoint_name: fetch")
            .replace("    routes:", "    routes:\n      - {id: retired, endpoint_name: get, protocol: http1, latency_ms: {p0: 80, p100: 80}}")
    );
    let candidate = parse(SCENE, REQUESTS).unwrap();
    let base = compile_baseline(&before, REQUESTS, &candidate, false).unwrap();
    let s = &base.scenarios[0];
    let entry = s.workload[0].entry;
    assert_eq!(base.routes[entry].id, "api.get");
    assert_eq!(base.routes[entry].name, "api.get");
    assert_eq!(
        base.routes.iter().filter(|r| r.name == "api.get").count(),
        1
    );
    assert_eq!(base.actors[s.events[0].actor].id, "api");
    assert_eq!(base.routes[s.calls[entry][0].target].id, "data.read");
    let objective =
        "invariants: [{name: quick, target: api.get, metric: failures, max: 0, window: 2s}]";
    let rules = crate::invariant::Rules::parse(&base, objective).unwrap();
    assert_eq!(rules.objectives[entry].len(), 1);

    // Neither the retired actor nor the retired operation may take the
    // shared route's place when its actual ID is absent.
    for missing in [
        before.replace("id: api", "id: gone"),
        before.replacen("id: get", "id: gone", 1),
    ] {
        let err = compile_baseline(&missing, REQUESTS, &candidate, false).unwrap_err();
        assert!(err.contains("unknown route api.get"), "{err}");
    }
}

#[test]
fn baseline_only_labels_cannot_bind_an_event_or_an_objective() {
    let candidate_doc = SCENE.replace(
        "    routes:",
        "    routes:\n      - {id: ping, endpoint_name: ping, protocol: http1, latency_ms: {p0: 1, p100: 1}}",
    );
    let candidate = parse(&candidate_doc, REQUESTS).unwrap();
    let old = candidate_doc.replace("id: ping", "id: old_ping");
    let base = compile_baseline(&old, REQUESTS, &candidate, false).unwrap();
    let objective =
        "invariants: [{name: quick, target: api.ping, metric: failures, max: 0, window: 2s}]";
    crate::invariant::Rules::parse(&candidate, objective).unwrap();
    assert!(
        matches!(crate::invariant::Rules::parse(&base, objective), Err(e) if e.contains("unknown route api.ping"))
    );

    let with_sink = format!(
        "{SCENE}
  - id: sink
    name: audit
    workers: 4
    routes: [{{id: put, endpoint_name: put, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}]"
    );
    let traffic = REQUESTS.replace("target: api", "target: audit");
    let candidate = parse(&with_sink, &traffic).unwrap();
    let old = with_sink.replace("id: sink", "id: previous");
    let err = compile_baseline(&old, &traffic, &candidate, false).unwrap_err();
    assert!(err.contains("unknown event target audit"), "{err}");
}

#[test]
fn inactive_queue_and_retry_settings_preserve_the_identical_latency_proof() {
    use serde_json::{Value, json};
    // Queue discipline is immaterial while no request queues.
    let scenarios = json!({"scenarios":[{"name":"test","duration":"10ms",
        "workload":[{"id":"a","journey":"api.get","rps":1000},
                    {"id":"b","journey":"api.get","rps":1000}],
        "journeys":[{"entry":"api.get","calls":[{"id":"read","target":"data.read"}]}]}]});
    let invariants = json!({"invariants":[{"name":"quick","target":"api.get",
        "metric":"latency","percentile":100,"window":"10ms","max":"3ms"}]});
    let scene = |capacity, discipline, delay| {
        let mut s: Value = serde_yaml_ng::from_str(SCENE).unwrap();
        for a in s["actors"].as_array_mut().unwrap() {
            a["workers"] = json!(16);
            a["queue"] = json!({"capacity":capacity, "discipline":discipline});
        }
        s["actors"][0]["routes"][0]["latency_ms"] = json!({"p0":2,"p100":2});
        let c = &mut s["actors"][0]["connections"][0];
        c["pool"] = json!({"size":16, "queue_capacity":capacity, "discipline":discipline});
        c["retry"] = json!({"max_attempts":1, "initial_delay_ms":delay, "jitter":"full"});
        s
    };
    for capacity in [0, 1, 2] {
        let request = json!({"scene":scene(capacity,"lifo",2),
            "baseline_scene":scene(capacity,"fifo",0), "scenarios":scenarios, "invariants":invariants});
        let reply = crate::api::Session::default()
            .execute("experiment.run", request, &Default::default())
            .unwrap();
        let runs = reply.data[0]["calibration"]["runs"].as_array().unwrap();
        assert!(!runs.is_empty());
        for case in runs {
            assert_eq!(case["new_failures"], 0, "{case}");
            assert_eq!(case["recoveries"], 0);
        }
    }
}

#[test]
fn connection_policies_distinguish_only_reachable_choices() {
    let compile = |pool: &str, retry: &str, extra: &str| {
        let scene = SCENE
            .replace(
                "pool: { size: 2 }",
                &format!("pool: {{ {pool} }}\n        {extra}"),
            )
            .replace(
                "max_attempts: 4, backoff: exponential, initial_delay_ms: 3, max_delay_ms: 10",
                retry,
            );
        parse(&scene, REQUESTS).unwrap().actors[0].connections[0].clone()
    };
    let pool = |p| compile(p, "", "");
    let retry = |r| compile("size: 1", r, "");
    let base = pool("size: 1");
    let idle = compile(
        "size: 1, reuse: fifo, acquire_timeout_ms: 7",
        "",
        "dns_ttl_ms: 0",
    );
    assert_eq!(base, idle);
    assert_eq!(idle.pool.acquire_timeout_ps, 7 * MS); // Still visible in describe.
    for (a, b) in [
        (
            "size: 2, min_size: 2",
            "size: 2, min_size: 2, idle_timeout_ms: 5",
        ),
        (
            "size: 2, max_lifetime_ms: 4",
            "size: 2, max_lifetime_ms: 4, idle_timeout_ms: 4",
        ),
        (
            "size: 2, idle_timeout_ms: 5",
            "size: 2, idle_timeout_ms: 5, idle_eviction: all",
        ),
    ] {
        assert_eq!(pool(a), pool(b));
    }
    for (a, b) in [
        ("size: 2", "size: 2, reuse: fifo"),
        (
            "size: 2, min_size: 2",
            "size: 2, min_size: 2, idle_timeout_ms: 5, idle_eviction: all",
        ),
        (
            "size: 2, max_lifetime_ms: 4",
            "size: 2, max_lifetime_ms: 4, idle_timeout_ms: 3",
        ),
        (
            "size: 2, queue_capacity: 1",
            "size: 2, queue_capacity: 1, acquire_timeout_ms: 7",
        ),
        (
            "size: 2, queue_capacity: 2",
            "size: 2, queue_capacity: 2, discipline: lifo",
        ),
    ] {
        assert_ne!(pool(a), pool(b));
    }
    assert_eq!(
        retry("max_attempts: 3"),
        retry("max_attempts: 3, jitter: full, backoff: exponential")
    );
    let linear = retry("max_attempts: 4, initial_delay_ms: 3, backoff: linear");
    assert_eq!(
        linear,
        retry("max_attempts: 4, initial_delay_ms: 3, backoff: exponential, max_delay_ms: 9")
    );
    assert_ne!(
        linear,
        retry("max_attempts: 4, initial_delay_ms: 3, backoff: exponential")
    );
    assert_ne!(
        linear,
        retry("max_attempts: 4, initial_delay_ms: 3, backoff: linear, jitter: full")
    );
    assert_ne!(base, retry("max_attempts: 2"));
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
        assert_eq!(
            [1, 2, 3].map(|i| retry.delay_ps(i, 0)),
            expected.map(|n| n * MS)
        );
    }
    let scene = SCENE.replace("backoff:", "jitter: full, backoff:");
    let retry = parse(&scene, REQUESTS).unwrap().actors[0].connections[0].retry;
    assert_eq!(retry.delay_ps(3, 0), 0);
    assert_eq!(retry.delay_ps(3, 1 << 63), 5 * MS);
    assert_eq!(retry.delay_ps(3, u64::MAX), 10 * MS);
}

#[test]
fn every_identity_is_required_even_without_call_prerequisites() {
    let check =
        |files: &[serde_json::Value; 2]| parse(&files[0].to_string(), &files[1].to_string());
    let files = [SCENE, REQUESTS].map(|s| serde_yaml_ng::from_str(s).unwrap());
    check(&files).unwrap();
    for (input, path) in [
        (0, "/actors/0"),
        (0, "/actors/1"),
        (0, "/actors/0/routes/0"),
        (0, "/actors/1/operations/0"),
        (1, "/scenarios/0/workload/0"),
        (1, "/scenarios/0/journeys/0/calls/0"),
    ] {
        let mut missing = files.clone();
        let row = missing[input]
            .pointer_mut(path)
            .unwrap()
            .as_object_mut()
            .unwrap();
        row.remove("id").unwrap();
        let err = check(&missing).unwrap_err();
        assert!(err.contains("missing field `id`"), "{path}: {err}");
    }
}

#[test]
fn reject_invalid_scenes_before_world_construction() {
    for (from, to, reason) in [
        ("max_connections: 20", "", "require max_connections"),
        ("workers: 4", "workers: 0", "nonzero"),
        ("name: api", "name: data", "duplicate actor"),
        ("id: api", "id: data", "duplicate actor id data"),
        ("id: api", "id: a.b", "invalid name"),
        (
            "    routes:",
            "    routes:\n      - {id: get, endpoint_name: another, protocol: http1, latency_ms: {p0: 5, p100: 5}}",
            "duplicate endpoint id get",
        ),
        (
            "    operations:",
            "    operations:\n      - {id: read, operation_name: another, protocol: postgres_simple, latency_ms: {p0: 5, p100: 5}}",
            "duplicate operation id read",
        ),
        ("size: 2", "size: 2, size: 3", "duplicate"),
        ("size: 2", "size: 2, eviction: oldest", "unknown field"),
        (
            "    routes:",
            "    routes:\n      - {id: other, endpoint_name: get, protocol: http1, latency_ms: {p0: 5, p100: 5}}",
            "duplicate endpoint get",
        ),
        ("postgres_simple", "http3", "http3"),
        ("postgres_simple", "http1", "require postgres_simple"),
        ("p99.2: 2", "p99.2: 80", "nondecreasing"),
        ("p100", "p99.20: 2, p100", "duplicate percentile"),
        ("p100", "p101", "invalid percentile"),
        ("timeout_ms: 20", "timeout_ms: 0", "timeout_ms"),
        ("size: 2", "size: 0", "pool.size"),
        (
            "size: 2",
            "size: 2, acquire_timeout_ms: 0",
            "pool.acquire_timeout_ms",
        ),
        (
            "max_attempts: 4, backoff: exponential, initial_delay_ms: 3",
            "max_attempts: 1, initial_delay_ms: 11",
            "retry.initial_delay_ms",
        ),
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
        (
            "    workload:",
            "    workload:\n      - {id: w0001, journey: api.get, rps: 1}",
            "duplicate workload id w0001",
        ),
        ("id: w0001", "id: a.b", "invalid name"),
        ("id: c0001", "id: a.b", "invalid name"),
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
        .replace("    routes:", "    routes:\n      - {id: extra, endpoint_name: extra, protocol: http1, latency_ms: {p0: 2, p100: 2}}");
    parse(&scene, &REQUESTS.replace("data.read", "api.extra")).unwrap();
    let err = parse(&scene, &REQUESTS.replace("data.read", "api.get")).unwrap_err();
    assert!(err.contains("cycle"));
    let disabled_cycle = REQUESTS
        .replace("data.read", "api.get")
        .replace("count: 2", "probability_ppm: 0");
    assert!(
        parse(&scene, &disabled_cycle)
            .unwrap_err()
            .contains("cycle")
    );
}

#[test]
fn disabled_steps_remain_visible_without_reserving_an_answer_or_a_gate() {
    let calls = |more: &str| {
        REQUESTS.replace(
            "{id: c0001, target: data.read, count: 2}",
            &format!("{{id: a, target: data.read}}, {{id: b, target: data.read, probability_ppm: 0, after: [a]}}{more}"),
        )
    };
    let simple = parse(SCENE, &calls("")).unwrap();
    assert!(simple.scenarios[0].gates[0].is_empty());
    assert_eq!(simple.scenarios[0].call_ids[0], ["a"]);
    let chain = parse(SCENE, &calls(", {id: c, target: data.read, after: [a]}")).unwrap();
    let s = &chain.scenarios[0];
    assert_eq!(s.call_ids[0], ["a", "c"]);
    assert_eq!(s.gates[0][0].unlocks, [1]);
    assert_eq!(s.gates[0][1].prerequisites, 1);
    let graph = crate::presentation::project(&chain, None, None, None, None, false, false).unwrap();
    let sites = &graph["edges"][0]["calls"];
    assert_eq!(sites[1]["id"], "b");
    assert_eq!(sites[1]["probability_ppm"], 0);
    assert_eq!(sites[1]["after_steps"], serde_json::json!([0]));
    assert_eq!(sites[2]["id"], "c");
    assert_eq!(sites[2]["after_steps"], serde_json::json!([0]));
}
