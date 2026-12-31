use super::*;
use std::fmt::Write;

pub fn render(graph: &Value, format: &str) -> Result<String, String> {
    let graph = Graph::deserialize(graph).map_err(|e| e.to_string())?;
    match format {
        "ascii" | "text" => Ok(ascii(&graph)),
        "mermaid" => Ok(mermaid(&graph)),
        _ => Err(format!("unsupported diagram format {format}")),
    }
}

fn details(node: &Node) -> String {
    let count = match &node.replicas {
        Replicas::Fixed(1) => "1 replica".to_string(),
        Replicas::Fixed(n) => format!("{n} replicas"),
        Replicas::Range(r) => format!("{}..{} replicas", r.min, r.max),
    };
    match node.max_connections {
        None => count,
        Some(n) if matches!(node.replicas, Replicas::Fixed(1)) => format!("{n} sessions"),
        Some(n) => format!("{count} x {n} sessions"),
    }
}

fn label(edge: &Edge, site: Option<&Site>) -> String {
    let mut label = String::new();
    if let Some(c) = site {
        if c.count > 1 {
            write!(label, "{}x ", c.count).unwrap()
        }
        if c.probability_ppm < 1_000_000 {
            write!(label, "{}ppm ", c.probability_ppm).unwrap()
        }
        if !c.after_steps.is_empty() {
            let steps = c
                .after_steps
                .iter()
                .map(|i| (i + 1).to_string())
                .collect::<Vec<_>>()
                .join(",");
            write!(label, "after {steps} ").unwrap();
        }
    } else {
        label.push_str("configured ");
    }
    label.push_str(&edge.protocol);
    if let Some(p) = &edge.pool {
        write!(label, " {}..{}", p.min_size, p.size).unwrap();
    }
    label
}

struct Branch<'a> {
    step: usize,
    label: String,
    route: &'a str,
    details: String,
}

// Keep the caller in one place while the viewer follows each branch to
// its destination. A shared connection can serve several different routes.
fn fanout(out: &mut String, src: &str, info: &str, branches: &mut [Branch<'_>]) {
    branches.sort_by_key(|b| b.step);
    let lhs = src.len().max(info.len()).max(12);
    let rhs = branches
        .iter()
        .map(|b| b.route.len())
        .max()
        .unwrap_or_default();
    let w = branches
        .iter()
        .map(|b| (b.label.len() + 1).min(28))
        .max()
        .unwrap_or_default()
        .max(12);
    let border = format!("+{}+", "-".repeat(lhs + 2));
    let callers = [
        format!("| {src:^lhs$} |"),
        format!("| {info:^lhs$} |"),
        border.clone(),
    ];
    let blank = " ".repeat(lhs + 4);
    writeln!(out, "{border}").unwrap();
    for (i, b) in branches.iter().enumerate() {
        let left = callers.get(i).unwrap_or(&blank);
        let join = if branches.len() == 1 {
            "---"
        } else if i == 0 {
            "--+"
        } else {
            "  +"
        };
        writeln!(
            out,
            "{left}{join}-- {:-<w$}--> [ {:<rhs$} | {} ]",
            format!("{} ", b.label),
            b.route,
            b.details
        )
        .unwrap();
    }
    for line in callers.iter().skip(branches.len()) {
        writeln!(out, "{line}").unwrap();
    }
}

fn ascii(graph: &Graph) -> String {
    let mut out = graph.scenarios.join(", ");
    if let Some(name) = &graph.journey {
        write!(out, "  |  journey {name}").unwrap();
    }
    if let Some(name) = &graph.service {
        write!(out, "  |  focus {name}").unwrap();
    }
    out.push('\n');
    for w in &graph.workload {
        let rps = if w.min_rps == w.max_rps {
            w.max_rps.to_string()
        } else {
            format!("{}..{}", w.min_rps, w.max_rps)
        };
        writeln!(
            out,
            "  {rps} rps -> {}   ({}..{} ms)",
            w.route,
            crate::input::ms(w.start_ps),
            crate::input::ms(w.end_ps)
        )
        .unwrap();
    }
    let nodes: BTreeMap<_, _> = graph.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    if graph.edges.iter().any(|e| e.pool.is_some()) {
        out.push_str("  Connection pools show min..max per caller replica.\n");
    }
    let mut linked = BTreeSet::new();
    let mut order = vec![];
    let mut groups = BTreeMap::new();
    for e in &graph.edges {
        linked.extend([&e.source, &e.target]);
        let mut add = |scenario, src, step, route, label| {
            let key = (scenario, src, e.source.as_str());
            groups
                .entry(key)
                .or_insert_with(|| {
                    order.push(key);
                    Vec::new()
                })
                .push(Branch {
                    step,
                    label,
                    route,
                    details: details(nodes[e.target.as_str()]),
                });
        };
        if e.calls.is_empty() {
            add("", e.source.as_str(), 0, e.target.as_str(), label(e, None));
        }
        for c in &e.calls {
            add(
                c.scenario.as_str(),
                c.source_route.as_str(),
                c.step,
                c.target_route.as_str(),
                label(e, Some(c)),
            );
        }
    }
    for key in order {
        if graph.scenarios.len() > 1 && !key.0.is_empty() {
            writeln!(out, "{}", key.0).unwrap()
        }
        fanout(
            &mut out,
            key.1,
            &details(nodes[key.2]),
            groups.get_mut(&key).unwrap(),
        );
    }
    for n in &graph.nodes {
        if !linked.contains(&n.id) {
            writeln!(out, "[ {} | {} ]", n.routes.join(", "), details(n)).unwrap();
        }
        if !n.instances.is_empty() {
            writeln!(out, "{}  |  {}", n.id, n.instances.join(", ")).unwrap();
        }
    }
    out
}

fn mermaid(graph: &Graph) -> String {
    let mut out = String::from("flowchart LR\n");
    let mut ids = BTreeMap::new();
    for (i, node) in graph.nodes.iter().enumerate() {
        ids.insert(node.id.as_str(), i);
        if !node.instances.is_empty() {
            writeln!(out, "  subgraph g{i}[\"{}\"]", node.id).unwrap();
            for (j, instance) in node.instances.iter().enumerate() {
                writeln!(out, "    p{i}_{j}[\"{instance}\"]").unwrap();
            }
        }
        let title = format!("{}<br/>{}", node.id, details(node));
        writeln!(out, "  n{i}[\"{title}\"]").unwrap();
        if !node.instances.is_empty() {
            out.push_str("  end\n")
        }
    }
    for w in &graph.workload {
        let id = ids[w.route.split_once('.').unwrap().0];
        let rate = if w.min_rps == w.max_rps {
            w.max_rps.to_string()
        } else {
            format!("{}..{}", w.min_rps, w.max_rps)
        };
        writeln!(
            out,
            "  load[\"Traffic\"] -->|\"{rate} rps to {}\"| n{id}",
            w.route
        )
        .unwrap();
    }
    for e in &graph.edges {
        let from = ids[e.source.as_str()];
        let to = ids[e.target.as_str()];
        if e.calls.is_empty() {
            writeln!(out, "  n{from} -.->|\"{}\"| n{to}", label(e, None)).unwrap();
        }
        for c in &e.calls {
            writeln!(
                out,
                "  n{from} -->|\"{} to {}<br/>{}\"| n{to}",
                c.source_route,
                c.target_route,
                label(e, Some(c))
            )
            .unwrap();
        }
    }
    out
}
