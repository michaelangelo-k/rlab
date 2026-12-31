use crate::{
    api::{Control, Session},
    calibration::Scope,
    experiment, input,
    invariant::Findings,
    presentation, rpc,
    world::Report,
};
use serde_json::{Value, json};
use std::process::ExitCode;

const HELP: &str = "rlab | Distributed systems simulator

  rlab describe scene.yaml scenarios.yaml [--journey NAME] [--format ascii|mermaid]
  rlab run|plan|explore scene.yaml scenarios.yaml invariants.yaml
        [--scenario NAME] [--replicas NAME=N] [--baseline-scene PATH]
  rlab run ... --validate-only [--explain]
  rlab run ... [--run-id ID]
  rlab run|explore ... [--record FILE] [--bucket 1s] [--checkpoint 1s]
  rlab plan|explore ... [--vary NAME.replicas] [--strategy exhaustive|boundary|sampled] [--budget N]
  rlab replay scene.yaml scenarios.yaml invariants.yaml --scenario NAME --at 500ms [--baseline-scene PATH] [--run-id ID]
  rlab inspect FILE --at 500ms [--trace]
  rlab series FILE --metric NAME [--from 0ms --to 5s --bucket 1s] [--service NAME] [--replica N]
        [--route SERVICE.ROUTE] [--status CLASS] [--destination NAME] [--format csv|vega-lite]
  rlab events FILE [--from 0ms --to 5s] [--kind KIND] [--target NAME] [--failures-only] [--limit N --offset N]
  rlab metadata|inputs|report|graph|results FILE
  rlab compare BEFORE AFTER
  rlab capabilities [TYPE] | metrics | version | api --stdio

Add --json or --yaml to any command. Exit 0 passed or query, 1 violation,
2 invalid or interrupted, 3 incomplete. See docs/manual/cli.md for semantics.";
fn findings(f: &Findings) {
    if let Some(a) = &f.paired {
        for line in a.lines() {
            println!("  {line}");
        }
    }
    for (name, v) in &f.violations {
        let at = v
            .first_ps
            .map_or("config".to_owned(), |t| format!("{}ms", input::ms(t)));
        if v.first_ps.is_none() {
            println!("  CONFIG  {name}");
        } else {
            println!("  FAIL  {name}  [{at}]");
        }
        println!("        {}", v.evidence);
    }
    for k in &f.insufficient {
        println!("  INSUFFICIENT  {k}")
    }
}
fn show(r: &Report, scope: Option<&Scope>) {
    if let Some(e) = &r.calibration {
        println!("  RESULTS  {}", e.summary());
    }
    if let Some(frame) = &r.snapshot {
        println!(
            "{}  |  {}ms  |  {} live operations",
            r.scenario,
            input::ms(r.tick_ps),
            frame.requests.len()
        );
        println!(
            "  {:<24} {:>12} {:>10} {:>10}",
            "replica", "workers", "queued", "sockets"
        );
        for (pod, a) in &frame.actors {
            println!(
                "  {pod:<24} {:>12} {:>10} {:>10}",
                format!("{}/{}", a.busy, a.workers),
                a.queued,
                a.open
            )
        }
        let mut detached = std::collections::BTreeMap::new();
        let mut blocked = std::collections::BTreeMap::new();
        for req in &frame.requests {
            for (route, count) in &req.blocked_calls {
                *blocked.entry(route).or_insert(0) += count;
            }
            if req.caller_done_ps.is_some() {
                *detached.entry(&req.route).or_insert(0) += 1;
            }
        }
        for (route, n) in detached {
            println!("  {route}  |  {n} still active after caller left");
        }
        for (route, n) in blocked {
            println!("  {route}  |  {n} waiting for prerequisite results");
        }
        for line in frame.changes.iter().take(5) {
            println!("  {line}")
        }
        findings(&r.findings);
        println!("  Snapshot only. Use --json for all active requests and pools.");
        return;
    }
    let status = if !r.findings.violations.is_empty()
        || r.calibration
            .as_ref()
            .is_some_and(|e| e.violations_observed)
    {
        "FAIL"
    } else if !r.findings.insufficient.is_empty() {
        "INCOMPLETE"
    } else {
        "PASS"
    };
    println!(
        "{status}  {}  |  {} requests  |  {} operations",
        r.scenario, r.requests, r.operations
    );
    println!(
        "  {:<24} {:>10} {:>10} {:>12}",
        "route", "attempts", "failed", "p99 (ok)"
    );
    for (name, s) in &r.routes {
        if scope.is_some_and(|s| s.omitted_names.contains(name)) {
            println!("  {name:<24}    OMITTED");
            continue;
        }
        let p = s
            .p99_ps
            .map_or("-".to_owned(), |t| format!("{}ms", input::ms(t)));
        println!("  {name:<24} {:>10} {:>10} {p:>12}", s.attempts, s.failures);
    }
    for (name, n) in &r.peak_connections {
        println!("  {name} peak open connections   {n}")
    }
    for (name, s) in &r.routes {
        if s.detached > 0 {
            println!(
                "  {name}  |  {} continued after caller left ({}ms total)",
                s.detached,
                input::ms(s.detached_ps)
            );
        }
    }
    findings(&r.findings);
    if status == "PASS" && r.failed_requests > 0 {
        println!(
            "  Only configured checks passed. {} external requests failed.",
            r.failed_requests
        );
    }
    for line in &r.findings.inapplicable {
        println!("  SKIP  {line}")
    }
}

fn encode_csv(mut data: Value) -> String {
    let metric = data["metric"].take();
    let scope = data["scope"].take();
    let rows = data["points"].as_array_mut().unwrap();
    if !scope.is_null() {
        if rows.is_empty() {
            rows.push(json!({"metric":metric,"coverage":"omitted"}));
        } else {
            for row in rows.iter_mut() {
                row["coverage"] = json!("partial");
            }
        }
        // Avoid repeating a potentially large exclusion list in every row.
        rows[0]["omitted_names"] = scope["omitted_names"].clone();
        rows[0]["run_id"] = scope["run_id"].clone();
    }
    let keys = rows
        .iter()
        .flat_map(|r| r.as_object().unwrap().keys())
        .collect::<std::collections::BTreeSet<_>>();
    let mut csv = keys
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(",");
    for row in rows.iter() {
        csv.push('\n');
        csv.push_str(
            &keys
                .iter()
                .map(|k| {
                    let value = &row[*k];
                    if value.is_null() {
                        return String::new();
                    }
                    let s = value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string());
                    if s.contains([',', '"', '\r', '\n']) {
                        format!("\"{}\"", s.replace('"', "\"\""))
                    } else {
                        s
                    }
                })
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    csv
}
fn chart(mut data: Value) -> Value {
    let mut title = data["metric"].as_str().unwrap().to_owned();
    let scope = data["scope"].take();
    if let Some(names) = scope["omitted_names"].as_array() {
        title.push_str(" — omitted ");
        title.push_str(
            &names
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    let points = data["points"].as_array_mut().unwrap();
    let y = ["p99", "max", "rps", "ratio", "count"]
        .into_iter()
        .find(|k| points.first().is_some_and(|p| p.get(k).is_some()))
        .unwrap_or("count");
    for row in points.iter_mut() {
        row["series"] = json!(
            [
                "service",
                "replica",
                "route",
                "destination",
                "protocol",
                "status"
            ]
            .iter()
            .filter_map(|&k| row.get(k))
            .map(|v| v
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string()))
            .collect::<Vec<_>>()
            .join(" / ")
        );
    }
    json!({"$schema":"https://vega.github.io/schema/vega-lite/v5.json","title":title,"data":{"values":points},
        "mark":{"type":"line","point":true},"encoding":{"x":{"field":"start_ms","type":"quantitative","title":"Simulation time (ms)"},
        "y":{"field":y,"type":"quantitative"},"color":{"field":"series","type":"nominal"}}})
}
fn output(method: &str, data: Value, format: &str) -> Result<(), String> {
    match format {
        "json" => println!("{data}"),
        "yaml" => print!("{}", crate::api::yaml(&data)?),
        "csv" => println!("{}", encode_csv(data)),
        "vega-lite" => println!("{}", chart(data)),
        _ => match method {
            "help" => println!("{HELP}"),
            "model.describe" | "recording.describe" => {
                println!("{}", presentation::render(&data, format)?)
            }
            "experiment.plan" | "experiment.explore" => println!("{}", experiment::render(&data)?),
            "experiment.run" | "simulation.replay" | "simulation.inspect" | "recording.report" => {
                let Value::Array(rows) = data else {
                    return Err("expected reports".into());
                };
                for mut row in rows {
                    let scope: Option<Scope> =
                        serde_json::from_value(row["scope"].take()).map_err(|e| e.to_string())?;
                    let report: Report = serde_json::from_value(row).map_err(|e| e.to_string())?;
                    show(&report, scope.as_ref());
                }
            }
            "model.validate" => {
                for mut r in data.as_array().unwrap().clone() {
                    let f: Findings = serde_json::from_value(r["configuration"].take())
                        .map_err(|e| e.to_string())?;
                    println!(
                        "{}  |  {} configuration violations",
                        r["scenario"].as_str().unwrap(),
                        f.violations.len()
                    );
                    if let Some(plan) = r.get("execution") {
                        println!(
                            "  Summary executor: {}. Recording: reference.",
                            plan["summary"].as_str().unwrap()
                        );
                        if let Some(reason) = plan["reason"].as_str() {
                            println!("  {reason}");
                        }
                    }
                    findings(&f);
                    for s in f.inapplicable {
                        println!("  SKIP  {s}");
                    }
                }
            }
            "system.capabilities" => {
                for (name, values) in data.as_object().unwrap() {
                    println!(
                        "{name:18} {}",
                        values
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| v.as_str().unwrap())
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
            }
            "metrics.query" => println!("{}", encode_csv(data)),
            _ => print!("{}", crate::api::yaml(&data)?),
        },
    }
    Ok(())
}

fn execute(args: &[String], format: &mut String) -> Result<u8, String> {
    let mut args = args.iter();
    let mut pos = Vec::new();
    let mut p = json!({});
    let mut trace = false;
    let mut stdio = false;
    let mut explicit = false;
    while let Some(k) = args.next() {
        if !k.starts_with("--") || k == "--help" {
            pos.push(k.as_str());
            continue;
        }
        if matches!(
            k.as_str(),
            "--json" | "--yaml" | "--format" | "--ascii" | "--mermaid"
        ) {
            if explicit {
                return Err("specify one output format".into());
            }
            explicit = true;
            *format = if k == "--format" {
                args.next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or("missing output format")?
                    .clone()
            } else {
                k[2..].to_string()
            };
            continue;
        }
        if k == "--trace" {
            trace = true;
            continue;
        }
        if k == "--stdio" {
            stdio = true;
            continue;
        }
        let key = k[2..].replace('-', "_");
        if k.contains('_') {
            return Err(format!("invalid option {k}"));
        }
        let key = key.as_str();
        let (key, value) = match key {
            "failures_only" | "validate_only" | "explain" | "expand_replicas" | "include_pools" => {
                (key, json!(true))
            }
            _ => {
                let value = args
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or_else(|| format!("missing value for {k}"))?;
                match key {
                    "from" | "to" | "at" | "bucket" | "checkpoint" => (
                        match key {
                            "from" => "from_ms",
                            "to" => "to_ms",
                            "at" => "at_ms",
                            "bucket" => "bucket_ms",
                            _ => "checkpoint_ms",
                        },
                        json!(value),
                    ),
                    "vary" | "replicas" => {
                        if p[key].is_null() {
                            p[key] = json!([]);
                        }
                        p[key].as_array_mut().unwrap().push(json!(value));
                        continue;
                    }
                    "replica" | "budget" | "limit" | "offset" => (
                        key,
                        json!(value.parse::<u64>().map_err(|_| format!("invalid {k}"))?),
                    ),
                    "run_id" | "scenario" | "metric" | "service" | "journey" | "status"
                    | "route" | "destination" | "record" | "protocol" | "target" | "kind"
                    | "strategy" | "baseline_scene" => (key, json!(value)),
                    _ => return Err(format!("invalid option {k}")),
                }
            }
        };
        if !p[key].is_null() {
            return Err(format!("duplicate option {k}"));
        }
        p[key] = value;
    }
    let command = pos.first().copied().unwrap_or("help");
    let paths = pos.get(1..).unwrap_or_default();
    let validate = p.as_object_mut().unwrap().remove("validate_only").is_some();
    if p.get("baseline_scene").is_some()
        && !matches!(command, "run" | "replay" | "plan" | "explore")
    {
        return Err("use --baseline-scene with run, replay, plan or explore".into());
    }
    if validate {
        if command != "run" {
            return Err("use --validate-only with run".into());
        }
        for option in ["record", "bucket_ms", "checkpoint_ms"] {
            if p.get(option).is_some() {
                let flag = option.trim_end_matches("_ms");
                return Err(format!("--{flag} conflicts with --validate-only"));
            }
        }
    } else if p.get("explain").is_some() {
        return Err("use --explain with run --validate-only".into());
    }
    if command == "api" {
        if !stdio
            || trace
            || !paths.is_empty()
            || p != json!({})
            || !matches!(format.as_str(), "json" | "yaml" | "text")
        {
            return Err("use api --stdio [--json|--yaml]".into());
        }
        rpc::serve(format == "yaml")?;
        return Ok(0);
    }
    if stdio || (trace && command != "inspect") {
        return Err("use --stdio with api or --trace with inspect".into());
    }
    let method = match command {
        "help" | "--help" | "-h" => "help",
        "version" => "system.version",
        "capabilities" => "system.capabilities",
        "metrics" => "metrics.list",
        "describe" => "model.describe",
        "run" if validate => "model.validate",
        "replay" => "simulation.replay",
        "plan" => "experiment.plan",
        "run" => "experiment.run",
        "explore" => "experiment.explore",
        "metadata" => "recording.metadata",
        "report" => "recording.report",
        "inputs" => "recording.inputs",
        "graph" => "recording.describe",
        "results" => "invariants.results",
        "series" => "metrics.query",
        "events" => "events.query",
        "inspect" => "simulation.inspect",
        "compare" => "experiments.compare",
        _ => return Err(HELP.into()),
    };
    let keys: &[&str] = match command {
        "run" | "replay" | "plan" | "explore" => &["scene", "scenarios", "invariants"],
        "describe" => &["scene", "scenarios"],
        "compare" => &["path", "other"],
        "capabilities" if paths.len() == 1 => &["group"],
        "metrics" | "capabilities" | "version" | "help" | "--help" | "-h" => &[],
        _ => &["path"],
    };
    if keys.len() != paths.len() {
        return Err(HELP.into());
    }
    for (k, v) in keys.iter().zip(paths) {
        p[*k] = json!(v);
    }
    let valid = match format.as_str() {
        "text" | "json" | "yaml" => true,
        "ascii" => matches!(command, "describe" | "graph" | "plan" | "explore"),
        "mermaid" => matches!(command, "describe" | "graph"),
        "csv" | "vega-lite" => command == "series",
        _ => false,
    };
    if !valid {
        return Err(format!("unsupported format {format} for {command}"));
    }
    if method == "help" {
        output(method, json!({"help":HELP}), format)?;
        return Ok(0);
    }
    let c = Control::default();
    let mut session = Session::default();
    let reply = if matches!(format.as_str(), "json" | "yaml" | "csv" | "vega-lite")
        || matches!(
            method,
            "metrics.query"
                | "events.query"
                | "experiments.compare"
                | "recording.metadata"
                | "recording.inputs"
                | "invariants.results"
        ) {
        session.execute(method, p, &c)?
    } else {
        session.raw(method, p, &c)?
    };
    if trace {
        use std::sync::atomic::Ordering::Relaxed;
        eprintln!(
            "{}",
            json!({"checkpoint_ms":crate::api::display_time(c.resume.load(Relaxed)),"events_executed":c.ticks.load(Relaxed)})
        );
    }
    output(method, reply.data, format)?;
    Ok(reply.code)
}

pub fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut format = "text".to_string();
    match execute(&args, &mut format) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            if args.iter().any(|a| a == "--yaml")
                || format == "yaml"
                || args.windows(2).any(|p| p == ["--format", "yaml"])
            {
                let _ = output("error", json!({"error":e}), "yaml");
            } else if args.iter().any(|a| a == "--json")
                || format == "json"
                || args.windows(2).any(|p| p == ["--format", "json"])
            {
                println!("{}", json!({"error":e}));
            } else {
                eprintln!("rlab: {e}");
            }
            ExitCode::from(2)
        }
    }
}
