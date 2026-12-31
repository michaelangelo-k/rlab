use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub fn render(result: &Value) -> Result<String, String> {
    let dimensions = result["dimensions"]
        .as_array()
        .ok_or("plan missing dimensions")?;
    let mut text = format!(
        "{}  |  {} of {} deployments  |  budget {}\n",
        result["strategy"].as_str().ok_or("plan missing strategy")?,
        result["planned"],
        result["total_configurations"],
        result["budget"]
    );
    if result["ready"] == false {
        text.push_str("Over budget. Pin a range, raise --budget, or use --strategy sampled.\n");
    }
    for axis in dimensions {
        writeln!(
            text,
            "  {}   {}..{} replicas",
            axis["name"].as_str().unwrap_or("?"),
            axis["min"],
            axis["max"]
        )
        .unwrap();
    }
    for (name, n) in result["pinned"]
        .as_object()
        .ok_or("plan missing selections")?
    {
        writeln!(text, "  {name}   {n} replicas (fixed)").unwrap();
    }
    for (name, db) in result["capacity"]
        .as_object()
        .ok_or("plan missing capacity")?
    {
        let worst = &db["worst_case"];
        let warm = &db["worst_case_minimums"];
        writeln!(text, "\n{name}  |  lowest headroom by pool demand").unwrap();
        for (label, point, demand) in [
            ("Full pools", worst, "pool_ceiling"),
            ("Warm minimums", warm, "minimum_sessions"),
        ] {
            writeln!(
                text,
                "  {label}   {} sessions   {} slots   database replicas {}",
                point[demand], point["session_limit"], point["replicas"]
            )
            .unwrap();
        }
        if worst["headroom"] == 0 {
            text.push_str("  Full pools would leave zero spare sessions.\n");
        }
        if worst["configured_overcommit"] == false
            && worst["single_replica_overcommit_possible"] == true
        {
            text.push_str("  Aggregate capacity fits. Routing can still overload one replica.\n");
        }
    }
    for (scenario, config) in result["worst_case_configuration"]
        .as_object()
        .ok_or("plan missing configuration checks")?
    {
        for (key, finding) in config["violations"]
            .as_object()
            .ok_or("plan missing configuration violations")?
        {
            writeln!(
                text,
                "  CONFIG  {scenario}  {key}\n        {}",
                finding["evidence"].as_str().ok_or("missing evidence")?
            )
            .unwrap();
        }
    }
    let Some(rows) = result["configurations"].as_array() else {
        return Ok(text);
    };
    writeln!(
        text,
        "\n{}  |  {} passed   {} failed   {} incomplete   {} untested",
        result["status"].as_str().unwrap_or("?").to_uppercase(),
        result["passed"],
        result["failed"],
        result["incomplete"],
        result["unexplored"]
    )
    .unwrap();
    if dimensions.len() == 2 && matrix(&mut text, dimensions, rows)? {
        return Ok(text);
    }
    writeln!(
        text,
        "\n  {:<26} {:<12} {:>12} {:>12}",
        "replicas", "checks", "requests", "failed"
    )
    .unwrap();
    for row in rows {
        let replicas = row["replicas"]
            .as_object()
            .ok_or("row missing replicas")?
            .iter()
            .map(|(k, n)| format!("{k}={n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let replicas = if replicas.is_empty() {
            "fixed"
        } else {
            &replicas
        };
        let status = row["status"].as_str().unwrap_or("?");
        if let Some(reports) = row["reports"].as_array() {
            let sum = |key: &str| reports.iter().filter_map(|r| r[key].as_u64()).sum::<u64>();
            writeln!(
                text,
                "  {replicas:<26} {status:<12} {:>12} {:>12}",
                sum("requests"),
                sum("failed_requests")
            )
            .unwrap();
        } else {
            writeln!(text, "  {replicas:<26} {status:<12} {}", row["error"]).unwrap();
        }
    }
    Ok(text)
}

fn matrix(text: &mut String, dimensions: &[Value], rows: &[Value]) -> Result<bool, String> {
    let x = dimensions[0]["name"]
        .as_str()
        .ok_or("missing column axis")?;
    let y = dimensions[1]["name"].as_str().ok_or("missing row axis")?;
    let mut columns = BTreeSet::new();
    let mut lines = BTreeSet::new();
    let mut cells = BTreeMap::new();
    for row in rows {
        let get = |name: &str| {
            row["replicas"][name]
                .as_u64()
                .ok_or("missing replica count")
        };
        let (col, line) = (get(x)?, get(y)?);
        columns.insert(col);
        lines.insert(line);
        cells.insert(
            (col, line),
            match row["status"].as_str() {
                Some("passed") => "o",
                Some("failed") => "X",
                _ => "?",
            },
        );
    }
    // A wide, sparse sample could otherwise expand quadratically.
    if columns.len() > 12 || lines.len() > 80 {
        return Ok(false);
    }
    writeln!(text, "\nColumns: {x} replicas    Rows: {y} replicas").unwrap();
    text.push_str("        ");
    for col in &columns {
        write!(text, "{col:>7}").unwrap();
    }
    text.push('\n');
    for line in lines {
        write!(text, "{line:>7} ").unwrap();
        for col in &columns {
            write!(text, "{:>7}", cells.get(&(*col, line)).unwrap_or(&".")).unwrap();
        }
        text.push('\n');
    }
    text.push_str("o passed    X failed    ? incomplete    . untested\n");
    Ok(true)
}
