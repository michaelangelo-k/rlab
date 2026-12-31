use std::fs;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const SCENE: &str = "actors:
  - id: api
    name: api
    workers: 8
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}]";
const EMPTY: &str = "invariants: []";

fn cli(args: &[&str], scene: &str, workloads: &str, checks: &str) -> Output {
    static RUN: AtomicUsize = AtomicUsize::new(0);
    let id = RUN.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("rlab-inputs-{}-{id}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_rlab"));
    command.args(args);
    for (name, value) in [
        ("scene", scene),
        ("scenarios", workloads),
        ("invariants", checks),
    ] {
        let file = path.join(name);
        fs::write(&file, value).unwrap();
        command.arg(&file);
    }
    let output = command.output().unwrap();
    fs::remove_dir_all(path).unwrap();
    output
}

#[test]
fn a_user_failure_limit_cannot_hide_a_base_deadline_violation() {
    let run = cli(
        &["run", "--json"],
        SCENE,
        "scenarios:
  - name: slow
    duration: 10ms
    workload: [{id: w0001, journey: api.get, rps: 1000, timeout_ms: 2}]",
        "invariants: [{name: latency_below_timeout, target: api.get, metric: failures, max: 0, window: 10ms}]",
    );
    assert_eq!(run.status.code(), Some(1), "{run:?}");
    let reports: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    let failures = &reports[0]["violations"];
    assert_eq!(failures["latency_below_timeout api.get"]["occurrences"], 10);
    assert_eq!(
        failures["user.latency_below_timeout api.get"]["occurrences"],
        1
    );
}

#[test]
fn fractional_traffic_cannot_pass_without_a_single_request() {
    for (duration, code, label) in [("100ms", 3, "INCOMPLETE"), ("20s", 0, "PASS")] {
        let run = cli(
            &["run"],
            SCENE,
            &format!(
                "scenarios:
  - name: load
    duration: {duration}
    workload: [{{id: w0001, journey: api.get, rps: 1}}]"
            ),
            EMPTY,
        );
        assert_eq!(run.status.code(), Some(code), "{run:?}");
        assert!(String::from_utf8_lossy(&run.stdout).contains(label));
    }
}

#[test]
fn human_validation_names_checks_that_could_not_apply() {
    let check = cli(
        &["run", "--validate-only"],
        SCENE,
        "scenarios: [{name: load, duration: 1s, workload: [{id: w0001, journey: api.get, rps: 100}]}]",
        EMPTY,
    );
    assert!(check.status.success());
    let text = String::from_utf8_lossy(&check.stdout);
    assert!(
        text.contains("SKIP") && text.contains("No database"),
        "{text}"
    );
}

#[test]
fn propagated_deadline_limits_the_next_hops_retry_budget() {
    // The gateway's own 20s timer is clipped to the client's remaining
    // budget. The last hop has three 4s attempts and no propagation.
    let scene = include_str!("fixtures/retry/scene.yaml").replace(
        "timeout_ms: 5000",
        "timeout_ms: 20000\n    propagate_deadline: true",
    );
    for deadline in [5_000, 12_000, 20_000] {
        let scenario = format!(
            "
scenarios:
  - name: reserve
    duration: 1s
    workload: [{{id: w0001, journey: checkout.submit, rps: 10, timeout_ms: {deadline}}}]
    journeys:
      - {{entry: checkout.submit, calls: [{{id: c0001, target: gateway.reserve}}]}}
      - {{entry: gateway.reserve, calls: [{{id: c0001, target: stock.hold}}]}}"
        );
        let run = cli(
            &["run", "--validate-only", "--json"],
            &scene,
            &scenario,
            EMPTY,
        );
        assert_eq!(
            run.status.code(),
            Some(i32::from(deadline < 20_000)),
            "{run:?}"
        );
        let reports: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
        let findings = &reports[0]["configuration"]["violations"];
        let front =
            &findings["retry_budget_fits_deadline client -> checkout.submit -> gateway.reserve"];
        assert_eq!(front.is_object(), deadline < 20_000);
        let last = &findings["retry_budget_fits_deadline checkout.submit -> gateway.reserve -> stock.hold"];
        assert_eq!(last.is_object(), deadline < 12_000);
        if deadline == 5_000 {
            let evidence = last["evidence"].as_str().unwrap();
            assert!(evidence.contains("5000ms") && evidence.contains("12000ms"));
        }
    }
}

#[test]
fn the_manual_scenario_drives_two_reads_per_api_request() {
    fn example(markdown: &str) -> &str {
        markdown
            .split_once("```yaml\n")
            .unwrap()
            .1
            .split_once("```")
            .unwrap()
            .0
    }

    let run = cli(
        &["run", "--json"],
        example(include_str!("../docs/manual/scene.md")),
        example(include_str!("../docs/manual/scenarios.md")),
        example(include_str!("../docs/manual/invariants.md")),
    );
    assert!(run.status.success(), "{run:?}");
    let reports: serde_json::Value = serde_json::from_slice(&run.stdout).unwrap();
    let result = &reports[0];
    assert_eq!(result["requests"], 10_000);
    assert_eq!(result["routes"]["data.read"]["attempts"], 20_000);
    assert_eq!(result["routes"]["api.get"]["failures"], 0);
}

#[test]
fn retry_volume_does_not_change_the_offered_rate_draws() {
    // Twenty rate windows each submit exactly five or ten requests.
    // Every downstream attempt expires, so changing only the retry count
    // consumes more timing draws without changing the external workload.
    let workload = "
scenarios:
  - name: vary
    duration: 2s
    workload:
      - id: w0001
        journey: api.request
        rps: {window: 100ms, points: [{percentile: p50, value: 50}, {percentile: p100, value: 100}]}
    journeys:
      - {entry: api.request, calls: [{id: c0001, target: db.read}]}";
    let run = |attempts| {
        let scene = format!(
            "
actors:
  - id: api
    name: api
    workers: 32
    routes: [{{id: request, endpoint_name: request, protocol: http1, latency_ms: {{p0: 7, p100: 7}}}}]
    connections:
      - target: db
        protocol: postgres_simple
        timeout_ms: 4
        pool: {{size: 32}}
        retry: {{max_attempts: {attempts}}}
  - id: db
    name: db
    workers: 32
    max_connections: 64
    operations: [{{id: read, operation_name: read, protocol: postgres_simple, latency_ms: {{p0: 7, p100: 7}}}}]"
        );
        let output = cli(&["run", "--json"], &scene, workload, EMPTY);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        let reports: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let requests = reports[0]["requests"].as_u64().unwrap();
        assert!((101..200).contains(&requests));
        assert_eq!(
            reports[0]["routes"]["db.read"]["reasons"]["timeout"],
            requests * attempts
        );
        requests
    };
    assert_eq!(run(1), run(3));
}

#[test]
fn discovery_agrees_with_the_approved_protocols_manual_and_base_layer() {
    let out = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .args(["capabilities", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let catalog: std::collections::BTreeMap<String, Vec<String>> =
        serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(catalog["protocols"], ["http1", "postgres_simple"]);
    let base: std::collections::BTreeMap<String, serde_yaml_ng::Value> =
        serde_yaml_ng::from_str(include_str!("../base_invariants.yaml")).unwrap();
    assert_eq!(
        catalog["invariants"]
            .iter()
            .collect::<std::collections::BTreeSet<_>>(),
        base.keys().collect()
    );
    let manual = include_str!("../docs/reference/capabilities.md");
    let rows = manual
        .lines()
        .filter(|l| l.starts_with("| `"))
        .collect::<Vec<_>>();
    assert_eq!(catalog.len(), rows.len());
    for (group, ids) in catalog {
        let row = format!("| `{group}` | `{}` |", ids.join("`, `"));
        assert!(
            rows.contains(&row.as_str()),
            "registry and manual disagree on {group}"
        );
    }
}

#[test]
fn response_class_controls_retries_only_on_the_http_hop() {
    let load = "
scenarios:
  - name: bench
    duration: 10ms
    workload: [{id: w0001, journey: api.get, rps: 1000}]
    journeys: [{entry: api.get, calls: [{id: c0001, target: catalog.get}]}]";
    for (class, calls, failed) in [
        ("2xx", 10, 0),
        ("3xx", 10, 0),
        ("4xx", 10, 10),
        ("5xx", 30, 10),
    ] {
        let scene = format!(
            "
actors:
  - id: api
    name: api
    workers: 32
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 1, p100: 1}}}}]
    connections:
      - {{target: catalog, protocol: http1, timeout_ms: 100, pool: {{size: 32}}, retry: {{max_attempts: 3}}}}
  - id: catalog
    name: catalog
    workers: 32
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 1, p100: 1}}, response_class: {class}}}]"
        );
        let result = cli(&["run", "--json"], &scene, load, EMPTY);
        assert!(result.status.success(), "{class}: {result:?}");
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report[0]["failed_requests"], failed, "{class}");
        assert_eq!(
            report[0]["routes"]["catalog.get"]["attempts"], calls,
            "{class}"
        );
        if failed > 0 {
            assert_eq!(report[0]["routes"]["catalog.get"]["reasons"][class], calls);
        }
    }

    let scene = format!(
        "{SCENE}
  - id: db
    name: db
    workers: 8
    max_connections: 20
    operations: [{{id: read, operation_name: read, protocol: postgres_simple, latency_ms: {{p0: 1, p100: 1}}, response_class: 2xx}}]"
    );
    let load = "scenarios: [{name: bench, duration: 1s, workload: [{id: w0001, journey: api.get, rps: 10}]}]";
    let invalid = cli(&["run", "--validate-only", "--json"], &scene, load, EMPTY);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&invalid.stdout).contains("response_class"));
}

#[test]
fn additional_database_attempts_leave_unrelated_processing_times_unchanged() {
    // At 1000 RPS the probe submits one request per tick. Its 2 ms deadline
    // separates the two latency values, making the draws visible as outcomes.
    let load = "
scenarios:
  - name: compare
    duration: 200ms
    workload:
      - {id: w0001, journey: api.get, rps: 1000}
      - {id: w0002, journey: probe.get, rps: 1000, timeout_ms: 2}
    events: [{target: probe, at: 40ms, duration: 50ms, extra_ms: 2}]
    journeys: [{entry: api.get, calls: [{id: c0001, target: db.read}]}]";
    let run = |attempts| {
        let scene = format!(
            "
actors:
  - id: api
    name: api
    workers: 32
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: 4, p100: 4}}}}]
    connections:
      - target: db
        protocol: postgres_simple
        timeout_ms: 2
        pool: {{size: 32}}
        retry: {{max_attempts: {attempts}}}
  - id: probe
    name: probe
    workers: 32
    routes:
      - id: get
        endpoint_name: get
        protocol: http1
        latency_ms: {{p0: 1, p100: 1}}
  - id: db
    name: db
    workers: 32
    max_connections: 64
    operations:
      - id: read
        operation_name: read
        protocol: postgres_simple
        latency_ms: {{p0: 4, p100: 4}}"
        );
        let result = cli(&["run", "--json"], &scene, load, EMPTY);
        assert_eq!(result.status.code(), Some(1), "{result:?}");
        let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        let routes = &report[0]["routes"];
        assert_eq!(routes["db.read"]["attempts"], 200 * attempts);
        let failures = routes["probe.get"]["reasons"]["timeout"].as_u64().unwrap();
        assert!((1..200).contains(&failures));
        failures
    };
    assert_eq!(run(1), run(3));
}

#[test]
fn capability_evidence_resolves_to_design_rule_and_executable_control() {
    use std::{collections::BTreeMap, path::Path};
    let out = Command::new(env!("CARGO_BIN_EXE_rlab"))
        .args(["capabilities", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let mut groups: BTreeMap<String, Vec<String>> = serde_json::from_slice(&out.stdout).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/formal");
    let table = include_str!("../docs/formal/coverage.md")
        .split_once("## Capability evidence")
        .unwrap()
        .1;
    for row in table
        .lines()
        .skip_while(|line| !line.starts_with("| Types "))
        .skip(2)
        .take_while(|line| line.starts_with('|'))
    {
        let cells = row
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect::<Vec<_>>();
        let [types, design, spec, test, prediction] = cells[..] else {
            panic!("{row}")
        };
        for group in types.split_whitespace() {
            assert!(
                groups.remove(group).is_some(),
                "unknown or repeated group {group}"
            );
        }
        let link = |cell: &str| {
            let (name, path) = cell
                .strip_prefix('[')
                .unwrap()
                .strip_suffix(')')
                .unwrap()
                .split_once("](")
                .unwrap();
            (name.to_owned(), path.to_owned())
        };
        assert!(
            !prediction.is_empty() && dir.join(link(design).1).is_file(),
            "{row}"
        );
        let (heading, rule) = link(spec);
        let slug = heading.to_ascii_lowercase().replace(' ', "-");
        assert_eq!(rule, format!("specification.md#{slug}"));
        assert!(
            include_str!("../docs/formal/specification.md")
                .lines()
                .any(|line| line.trim_start_matches('#').trim_start() == heading),
            "{row}"
        );
        let (name, path) = link(test);
        let source = fs::read_to_string(dir.join(path)).unwrap();
        assert!(
            source.contains(&format!("#[test]\nfn {name}()")),
            "missing test {name}"
        );
    }
    assert!(
        groups.is_empty(),
        "missing capability evidence for {:?}",
        groups.keys()
    );
}

#[test]
fn prerequisite_ids_are_strings_including_numeric_looking_ids() {
    let scene = include_str!("fixtures/chain/scene.yaml");
    for id in ["1", "true"] {
        let traffic = include_str!("fixtures/chain/scenarios.yaml")
            .replace("id: quote", &format!("id: \"{id}\""));
        let run = |value: &str| {
            cli(
                &["run", "--validate-only"],
                scene,
                &traffic.replace("- quote", &format!("- {value}")),
                EMPTY,
            )
        };
        let quoted = run(&format!("\"{id}\""));
        // The valid request chain exceeds the caller's timeout.
        assert_eq!(quoted.status.code(), Some(1), "{quoted:?}");
        let unquoted = run(id);
        assert_eq!(unquoted.status.code(), Some(2), "{unquoted:?}");
        assert!(String::from_utf8_lossy(&unquoted.stderr).contains("after"));
    }
}

#[test]
fn cli_preserves_the_last_picosecond_in_latency_and_timeout_evidence() {
    let scene = SCENE.replace(
        "p0: 2, p100: 2",
        "p0: 10800000.000000001, p100: 10800000.000000001",
    );
    let traffic = "scenarios: [{name: long, duration: 1ms, workload: [{id: w, journey: api.get, rps: 1000}]}]";
    let result = cli(&["run"], &scene, traffic, EMPTY);
    let text = String::from_utf8_lossy(&result.stdout);
    assert!(text.contains("10800000.000000001ms"), "{text}");
    let timeout = traffic.replace("rps: 1000", "rps: 1000, timeout_ms: 10800000.000000001");
    let result = cli(&["run"], &scene, &timeout, EMPTY);
    let text = String::from_utf8_lossy(&result.stdout);
    assert!(text.contains("[10800000.000000001ms]"), "{text}");
}
