use serde_json::{Value, json};
use std::{
    fs,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

const SCENE: &str = "
actors:
  - id: search
    name: search
    replicas: {min: 1, max: 3}
    workers: 4
    routes:
      - {id: find, endpoint_name: find, protocol: http1, latency_ms: {p0: 1, p100: 1}}
    connections:
      - {target: catalog, protocol: postgres_simple, timeout_ms: 10, pool: {size: 5, min_size: 2}}
  - id: cart
    name: cart
    workers: 4
    routes:
      - {id: submit, endpoint_name: submit, protocol: http1, latency_ms: {p0: 1, p100: 1}}
    connections:
      - {target: price, protocol: http1, timeout_ms: 20, pool: {size: 4}}
  - id: price
    name: price
    workers: 4
    routes:
      - {id: quote, endpoint_name: quote, protocol: http1, latency_ms: {p0: 1, p100: 1}}
    connections:
      - {target: catalog, protocol: postgres_simple, timeout_ms: 10, pool: {size: 5}}
  - id: catalog
    name: catalog
    max_connections: 6
    workers: 6
    operations:
      - {id: read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 1, p100: 1}}
";
const SCENARIOS: &str = "
scenarios:
  - name: sale
    duration: 100ms
    workload:
      - {id: w0001, journey: buy, rps: 100}
    journeys:
      - alias: buy
        entry: cart.submit
        calls: [{id: c0001, target: price.quote}]
      - {entry: price.quote, calls: [{id: c0001, target: catalog.read}]}
";
const RULES: &str = "
invariants:
  - {name: availability, target: cart.submit, metric: success_rate, window: 100ms, min: 100%}
";

fn output(scene: &str, args: &[&str], code: i32) -> String {
    invoke(scene, SCENARIOS, RULES, args, code)
}

fn invoke(scene: &str, scenarios: &str, rules: &str, args: &[&str], code: i32) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "rlab-grid-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&path).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rlab"));
    cmd.arg(args[0]);
    for (name, data) in [
        ("scene.yaml", scene),
        ("scenarios.yaml", scenarios),
        ("invariants.yaml", rules),
    ] {
        if args[0] == "describe" && name == "invariants.yaml" {
            continue;
        }
        let file = path.join(name);
        fs::write(&file, data).unwrap();
        cmd.arg(file);
    }
    let out = cmd.args(&args[1..]).output().unwrap();
    fs::remove_dir_all(&path).unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        out.status.code(),
        Some(code),
        "{args:?} {text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

fn cli(scene: &str, args: &[&str], code: i32) -> Value {
    let mut flags = args.to_vec();
    flags.push("--json");
    serde_json::from_str(&output(scene, &flags, code)).unwrap()
}

#[test]
fn overcommitted_pool_ceiling_is_distinct_from_observed_refusals() {
    // search never gets traffic. Its 2 pre-opened sessions per replica
    // leave space for checkout at 1 and 2 replicas, none at 3.
    let plan = cli(SCENE, &["plan"], 0);
    assert_eq!(plan["total_configurations"], 3);
    let db = &plan["capacity"]["catalog"];
    assert_eq!(db["at_min"]["pool_ceiling"], 10);
    assert_eq!(db["at_min"]["configured_overcommit"], true);
    assert_eq!(db["at_max"]["minimum_sessions"], 6);
    assert_eq!(db["at_max"]["unsatisfiable_minimums"], false);
    let sweep = cli(SCENE, &["explore"], 1);
    // Every deployment permits more than six connections, even though
    // checkout only encounters refusals on the third.
    assert_eq!(sweep["passed"], 0);
    assert_eq!(sweep["failed"], 3);
    let rows = sweep["configurations"].as_array().unwrap();
    assert_eq!(rows[0]["capacity"]["catalog"]["refusals"], 0);
    assert_eq!(rows[2]["capacity"]["catalog"]["refusals"], 10);
    for (i, row) in rows.iter().enumerate() {
        let select = format!("search={}", i + 1);
        let direct = cli(SCENE, &["run", "--replicas", &select], 1);
        assert_eq!(direct[0]["failed_requests"], if i == 2 { 10 } else { 0 });
        assert_eq!(
            direct[0]["violations"]["database_pools_fit_capacity catalog"]["occurrences"],
            1
        );
        assert_eq!(
            direct[0]["database_capacity"]["catalog"]["pool_ceiling"],
            5 * (i + 2)
        );
        assert_eq!(row["replicas"], json!({"search":i+1}));
        // Accounting covers the sweep up to this point.
        let mut point = row["reports"].clone();
        point[0]["calibration"]["work"] = Value::Null;
        let mut single = direct;
        single[0]["calibration"]["work"] = Value::Null;
        assert_eq!(point, single);
    }
}

#[test]
fn arithmetic_includes_idle_clients_and_mixed_corners() {
    let scene = SCENE.replace("max: 3", "max: 4").replace(
        "max_connections: 6",
        "replicas: {min: 1, max: 2}\n    max_connections: 6",
    );
    let plan = cli(&scene, &["plan"], 0);
    assert_eq!(plan["total_configurations"], 8);
    let db = &plan["capacity"]["catalog"];
    assert_eq!(db["at_max"]["session_limit"], 12);
    assert_eq!(db["at_max"]["minimum_sessions"], 8);
    assert_eq!(db["at_max"]["unsatisfiable_minimums"], false);
    assert_eq!(db["worst_case"]["session_limit"], 6);
    assert_eq!(db["worst_case"]["unsatisfiable_minimums"], true);
    let at_risk = cli(
        &scene,
        &[
            "run",
            "--validate-only",
            "--replicas",
            "search=4",
            "--replicas",
            "catalog=1",
        ],
        1,
    );
    let corner = &plan["worst_case_configuration"]["sale"];
    assert_eq!(
        corner["violations"],
        at_risk[0]["configuration"]["violations"]
    );
    assert_eq!(
        db["worst_case"],
        at_risk[0]["configuration"]["database_capacity"]["catalog"]
    );
    assert!(
        corner["violations"]["database_pools_fit_capacity catalog"]["evidence"]
            .as_str()
            .unwrap()
            .contains("minimum")
    );
    let selected = cli(
        &scene,
        &[
            "plan",
            "--vary",
            "catalog.replicas",
            "--replicas",
            "search=2",
        ],
        0,
    );
    assert_eq!(selected["total_configurations"], 2);
    assert_eq!(
        selected["capacity"]["catalog"]["at_max"]["minimum_sessions"],
        4
    );
    let scene = scene.replace("max_connections: 6", "max_connections: 8");
    let selected = cli(
        &scene,
        &["plan", "--replicas", "search=2", "--replicas", "catalog=2"],
        0,
    );
    let capacity = &selected["capacity"]["catalog"]["at_min"];
    assert_eq!(capacity["configured_overcommit"], false);
    assert_eq!(capacity["single_replica_overcommit_possible"], true);
    assert_eq!(
        selected["worst_case_configuration"]["sale"]["occurrences"],
        0
    );
    let direct = cli(
        &scene,
        &[
            "run",
            "--validate-only",
            "--replicas",
            "search=2",
            "--replicas",
            "catalog=2",
        ],
        0,
    );
    assert_eq!(
        &direct[0]["configuration"]["database_capacity"]["catalog"],
        capacity
    );
}

#[test]
fn sampled_and_boundary_sweeps_report_partial_evidence() {
    let scene = SCENE
        .replace("max_connections: 6", "max_connections: 32")
        .replace(
            "    name: cart\n",
            "    name: cart\n    replicas: {min: 2, max: 5}\n",
        );
    let plan = cli(&scene, &["plan", "--budget", "5"], 0);
    assert_eq!(plan["total_configurations"], 12);
    assert_eq!(plan["ready"], false);
    cli(&scene, &["explore", "--budget", "5"], 2);
    cli(
        &scene,
        &["explore", "--strategy", "boundary", "--budget", "3"],
        2,
    );
    let boundaries = cli(
        &scene,
        &["explore", "--strategy", "boundary", "--budget", "4"],
        3,
    );
    assert_eq!(boundaries["status"], "incomplete");
    assert_eq!(boundaries["unexplored"], 8);
    assert_eq!(boundaries["passed"], 4);
    let expected = [(2, 1), (2, 3), (5, 1), (5, 3)];
    for (row, (cart, search)) in boundaries["configurations"]
        .as_array()
        .unwrap()
        .iter()
        .zip(expected)
    {
        assert_eq!(row["replicas"], json!({"cart":cart,"search":search}));
    }
    let sample = || {
        cli(
            &scene,
            &["explore", "--strategy", "sampled", "--budget", "5"],
            3,
        )
    };
    let subset = sample();
    assert_eq!(subset, sample());

    assert_eq!(subset["executed"], 5);
    assert_eq!(subset["unexplored"], 7);
    let all = cli(&scene, &["explore"], 0);
    assert_eq!(all["coverage_percent"], 100.0);
    for row in subset["configurations"].as_array().unwrap() {
        let found = all["configurations"]
            .as_array()
            .unwrap()
            .iter()
            .find(|other| other["replicas"] == row["replicas"])
            .unwrap();
        let strip_work = |v: &Value| {
            let mut reports = v["reports"].clone();
            reports[0]["calibration"]["work"] = Value::Null;
            reports
        };
        assert_eq!(strip_work(row), strip_work(found));
    }
    let matrix = output(
        &scene,
        &[
            "explore",
            "--vary",
            "search.replicas",
            "--vary",
            "cart.replicas",
        ],
        0,
    );
    assert!(matrix.contains("Columns: search replicas    Rows: cart replicas"));
    assert!(matrix.contains("o passed"));
}

#[test]
fn no_implicit_choices_or_silently_discarded_inputs() {
    for bad in [
        "min: 0, max: 3",
        "min: 3, max: 2",
        "min: 1",
        "min: 1, min: 2, max: 3",
        "min: 1, max: 2, step: 1",
        "min: 1, max: 100001",
        "min: true, max: 3",
        "min: 1, max: null",
    ] {
        cli(&SCENE.replace("min: 1, max: 3", bad), &["plan"], 2);
    }
    for flags in [
        &["run"][..],
        &["run", "--replicas", "search=4"],
        &["run", "--replicas", "cart=1"],
        &["run", "--replicas", "search=1", "--replicas", "search=2"],
        &["plan", "--vary", "cart.replicas"],
        &[
            "plan",
            "--vary",
            "search.replicas",
            "--replicas",
            "search=2",
        ],
        &["plan", "--vary", "search.workers"],
        &["plan", "--strategy", "magic"],
        &["plan", "--budget", "0"],
        &["plan", "--budget", "10001"],
    ] {
        cli(SCENE, flags, 2);
    }
    let unsupported = SCENE.replace(
        "target: price, protocol: http1",
        "target: price, protocol: http3",
    );
    cli(&unsupported, &["plan"], 2);
    let duplicate = SCENE.replace(
        "target: price, protocol: http1",
        "target: price, protocol: http1, protocol: http1",
    );
    cli(&duplicate, &["describe"], 2);
    let fitting = SCENE.replace("max_connections: 6", "max_connections: 10");
    let single = fitting.replace("{min: 1, max: 3}", "1");
    assert_eq!(cli(&single, &["explore"], 0)["executed"], 1);
    let equal = fitting.replace("max: 3", "max: 1");
    assert_eq!(cli(&equal, &["run"], 0), cli(&single, &["run"], 0));
}

#[test]
fn graph_filter_preserves_actual_calls_and_idle_edges_are_distinct() {
    let all = cli(SCENE, &["describe"], 0);
    let nodes = all["nodes"].as_array().unwrap();
    let search = nodes.iter().find(|n| n["id"] == "search").unwrap();
    assert_eq!(search["replicas"], json!({"min":1,"max":3}));
    let edges = all["edges"].as_array().unwrap();
    assert_eq!(edges.len(), 3);
    let unused = edges.iter().find(|e| e["source"] == "search").unwrap();
    assert_eq!(unused["calls"], json!([]));
    let graph = cli(
        SCENE,
        &["describe", "--journey", "buy", "--include-pools"],
        0,
    );
    assert_eq!(graph["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(graph["edges"].as_array().unwrap().len(), 2);
    assert_eq!(graph["edges"][0]["source"], "cart");
    assert_eq!(graph["edges"][0]["calls"][0]["target_route"], "price.quote");
    assert_eq!(graph["edges"][1]["pool"]["size"], 5);
    assert_eq!(graph["edges"][1]["protocol"], "postgres_simple");
    let focus = cli(SCENE, &["describe", "--service", "catalog"], 0);
    assert_eq!(focus["edges"].as_array().unwrap().len(), 2);
    assert_eq!(focus["nodes"].as_array().unwrap().len(), 3);
    cli(
        SCENE,
        &["describe", "--journey", "buy", "--service", "search"],
        2,
    );
    cli(SCENE, &["describe", "--journey", "absent"], 2);
    cli(SCENE, &["describe", "--expand-replicas"], 2);
    let expanded = cli(
        SCENE,
        &["describe", "--expand-replicas", "--replicas", "search=2"],
        0,
    );
    let names = &expanded["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "search")
        .unwrap()["instances"];
    assert_eq!(*names, json!(["search-0", "search-1"]));
    let text = output(SCENE, &["describe", "--journey", "buy"], 0);
    assert!(text.contains("cart.submit") && text.contains("catalog.read") && text.contains("->"));
    let mermaid = output(
        SCENE,
        &["describe", "--journey", "buy", "--format", "mermaid"],
        0,
    );
    assert!(
        mermaid.starts_with("flowchart LR")
            && mermaid.contains("price.quote")
            && mermaid.contains("-->")
    );
    assert!(!mermaid.contains("search"));
}

#[test]
fn scaling_an_unrelated_idle_service_cannot_reseed_a_random_balancer() {
    let scene="
actors:
  - id: a
    name: a
    replicas: {min: 1, max: 2}
    workers: 1
    routes: [{id: idle, endpoint_name: idle, protocol: http1, latency_ms: {p0: 0, p100: 0}}]
  - id: b
    name: b
    workers: 5
    routes: [{id: page, endpoint_name: page, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
    connections:
      - {target: db, balance: random, protocol: postgres_simple, timeout_ms: 100, pool: {size: 10, min_size: 4}}
  - id: db
    name: db
    workers: 4
    replicas: 2
    max_connections: 10
    operations: [{id: get, operation_name: get, protocol: postgres_simple, latency_ms: {p0: 1, p100: 1}}]
";
    let scenarios = "
scenarios:
  - name: test
    duration: 10ms
    workload: [{id: w0001, rps: 1000, journey: b.page}]
";
    let output = invoke(
        scene,
        scenarios,
        "invariants: []",
        &["explore", "--json"],
        0,
    );
    let sweep: Value = serde_json::from_str(&output).unwrap();
    let rows = &sweep["configurations"];
    assert_eq!(
        rows[0]["reports"][0]["peak_connections"],
        rows[1]["reports"][0]["peak_connections"]
    );
}
