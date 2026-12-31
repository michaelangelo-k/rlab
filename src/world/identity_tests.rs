use super::*;

const ACTORS: &str = r#"
actors:
  - id: payer
    name: api
    workers: 4
    routes: [{id: pay, endpoint_name: submit, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
    connections:
      - {target: ledger, protocol: http1, timeout_ms: 25, pool: {size: 16}, balance: random}
  - id: store
    name: ledger
    workers: 16
    replicas: 3
    routes: [{id: persist, endpoint_name: write, protocol: http1, latency_ms: {p0: 2, p100: 2}}]
"#;
const TRAFFIC: &str = r#"
scenarios:
  - name: test
    duration: 10ms
    workload: [{id: batch, journey: api.submit, rps: 1000}]
    journeys:
      - entry: api.submit
        calls:
          - {id: save, target: ledger.write, count: 6, after: [check], probability_ppm: 500000}
          - {id: check, target: ledger.write}
"#;

#[test]
fn stable_ids_are_required_and_scoped() {
    parse(ACTORS, TRAFFIC).unwrap();
    for scene in [
        ACTORS.replace("id: payer", ""),
        ACTORS.replace("id: payer", "id: store"),
        ACTORS.replace("id: pay, ", ""),
        ACTORS.replace("id: pay, ", "id: bad.id, "),
        ACTORS.replace("id: pay, ", "id: 42, "),
    ] {
        assert!(parse(&scene, TRAFFIC).is_err(), "{scene}");
    }
    for traffic in [
        TRAFFIC.replace("id: batch, ", ""),
        TRAFFIC.replace("id: save, ", ""),
        TRAFFIC.replace("id: save, ", "id: check, "),
        TRAFFIC.replace(
            "rps: 1000}",
            "rps: 1000}, {id: batch, journey: ledger.write, rps: 1}",
        ),
    ] {
        assert!(parse(ACTORS, &traffic).is_err(), "{traffic}");
    }
    parse(&ACTORS.replace("id: persist", "id: pay"), TRAFFIC).unwrap();
}

#[derive(Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Live {
    at: Time,
    key: u64,
    route: String,
    replica: Option<usize>,
    started: Time,
    deadline: Option<Time>,
    parent: Option<(u64, usize)>,
}

fn history(m: &Model) -> (Vec<Live>, u64, u64) {
    let rules = Rules::parse(m, "invariants: []").unwrap();
    let mut live = vec![];
    let result = execute(m, &m.scenarios[0], &rules, None, None, None, |k, _| {
        for r in k.jobs.slots.iter().flatten() {
            live.push(Live {
                at: k.now,
                key: r.key,
                route: m.routes[r.route].id.clone(),
                replica: r.pod.map(|p| k.pods[p].number),
                started: r.start,
                deadline: r.deadline,
                parent: r
                    .parent
                    .map(|b| (k.jobs.get(b.parent).unwrap().key, b.copy)),
            });
        }
        Ok(())
    })
    .unwrap();
    live.sort();
    (live, result.operations, result.failed_requests)
}

#[test]
fn gated_probabilistic_copies_keep_their_original_addresses() {
    // Independent vectors from the documented counter equations. The third
    // request selects copies 1 and 4. Both start only after check succeeds.
    let m = parse(ACTORS, TRAFFIC).unwrap();
    let mut copies: Vec<_> = history(&m)
        .0
        .into_iter()
        .filter_map(|r| {
            let (key, copy) = r.parent?;
            (key == 0xe782_4d8c_e5e0_a56b && r.at == 5 * MS).then_some((copy, r.key, r.started))
        })
        .collect();
    copies.sort();
    assert_eq!(
        copies,
        [
            (1, 0xcdad_b33b_cdbe_efbb, 4 * MS),
            (4, 0xfd71_3045_3cff_2903, 4 * MS)
        ]
    );
}

#[test]
fn renames_extra_slots_and_disabled_calls_preserve_live_routes_and_draws() {
    let reference = parse(ACTORS, TRAFFIC).unwrap();
    let expected = history(&reference);
    assert!(expected.0.iter().filter_map(|r| r.replica).any(|p| p > 0));
    // Swap labels so that resolving a baseline by name would bind the API
    // to the wrong service. The baseline uses its own names for pool links.
    let swap = |s: &str| {
        s.replace("api", "temp")
            .replace("ledger", "api")
            .replace("temp", "ledger")
            .replace("submit", "post")
            .replace("write", "put")
    };
    let renamed = parse(&swap(ACTORS), &swap(TRAFFIC)).unwrap();
    let baseline = compile_baseline(ACTORS, &swap(TRAFFIC), &renamed, false).unwrap();
    assert_eq!(history(&renamed), expected);
    assert_eq!(baseline.routes[0].name, "ledger.post");
    assert_eq!(history(&baseline), expected);
    let additional = format!(
        "{ACTORS}
  - id: aaa
    name: z
    workers: 1
    routes: [{{id: pay, endpoint_name: submit, protocol: http1, latency_ms: {{p0: 20, p100: 20}}}}]"
    );
    let disabled = TRAFFIC.replace(
        "calls:",
        "calls:
          - {id: abc, target: ledger.write, probability_ppm: 0}",
    );
    assert_eq!(history(&parse(&additional, &disabled).unwrap()), expected);
    let changed = ACTORS.replace(
        "latency_ms: {p0: 2, p100: 2}",
        "latency_ms: {p0: 3, p100: 3}",
    );
    assert_ne!(history(&parse(&changed, TRAFFIC).unwrap()), expected);
}

#[test]
fn declaration_order_and_redundant_worker_boundaries_disappear_in_compilation() {
    let traffic = TRAFFIC.replace(
        "rps: 1000}",
        "rps: 500}, {id: user, journey: api.submit, rps: 500}",
    );
    let baseline = format!(
        "{traffic}
    events:
      - {{target: api, at: 1ms, duration: 7ms, workers: 2}}"
    );
    let mut reversed: serde_json::Value = serde_yaml_ng::from_str(&traffic).unwrap();
    let scenario = &mut reversed["scenarios"][0];
    scenario["workload"].as_array_mut().unwrap().reverse();
    scenario["journeys"][0]["calls"]
        .as_array_mut()
        .unwrap()
        .reverse();
    scenario["events"] = serde_json::json!([
        {"target": "api", "at": "3ms", "duration": "5ms", "workers": 2},
        {"target": "api", "at": "1ms", "duration": "2ms", "workers": 2},
        {"target": "api", "at": "8ms", "duration": "1ms", "workers": 4}
    ]);
    let mut actors: serde_json::Value = serde_yaml_ng::from_str(ACTORS).unwrap();
    actors["actors"].as_array_mut().unwrap().reverse();
    let original = parse(ACTORS, &baseline).unwrap();
    let other = parse(&actors.to_string(), &reversed.to_string()).unwrap();
    assert_eq!(other.scenarios[0].events.len(), 1);
    assert_eq!(history(&original), history(&other));
}
