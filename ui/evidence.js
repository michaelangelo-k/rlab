import { omissions, patternName } from "./patterns.js";
// Share the compiled identities between the catalog and state inspector.
// Text in "insufficient" can also describe calibration or an unfinished search.
export function indexEvidence({ report, graph, raw }) {
  const sources = new Map((raw?.invariants?.invariants ?? []).map((r) => [r.name, r]));
  const targets = new Map();
  const actors = new Map();
  const routes = new Map();
  for (const actor of graph.nodes) {
    const service = actor.id;
    actors.set(actor.actor_id, { service });
    actor.route_ids.forEach((id, i) => routes.set(id, { service, route: actor.routes[i] }));
  }
  const definitions = new Map();
  for (const [name, evidence] of Object.entries(report.objectives)) {
    const rule = sources.get(name);
    const target = routes.get(evidence.route_id);
    const gaps = [];
    if (!evidence.windows.length) gaps.push("No observations.");
    for (const w of evidence.windows) {
      if (w.outcome === "insufficient")
        gaps.push(
          w.start_ms + " ms · " + w.eligible + " eligible samples, needs " + evidence.rule.need + ".",
        );
    }
    for (const gap of report.gaps) {
      if (typeof gap === "string") gaps.push(gap.replaceAll("_", " "));
      else if (gap.censored_route?.route === evidence.route_id)
        gaps.push("Censored response times affect " + target.route + ".");
    }
    definitions.set(evidence.key, { name, rule, target: target.route, gaps });
    targets.set(evidence.key, target);
  }
  // "red-0" could mean the service red-0 or the first replica of red.
  // Resolve the engine's typed subject before opening a finding.
  for (const [key, { subject }] of Object.entries(report.violations)) {
    if (!subject) continue;
    const [kind, value] = Object.entries(subject)[0];
    let target;
    switch (kind) {
      case "deadline":
        target = routes.get(value);
        break;
      case "acquisition":
        target = routes.get(value[0]);
        break;
      case "budget":
        target = routes.get(value[0] ?? value[1]);
        break;
      case "capacity":
        target = actors.get(value);
        break;
      case "worker":
      case "queue":
      case "connections":
      case "pool":
      case "pool_queue":
        target = actors.get(value[0]);
        break;
    }
    if (target) targets.set(key, target);
  }
  return { definitions, targets };
}

const num = (n) => n.toLocaleString("en-US", { maximumFractionDigits: 9 });
export const labels = {
  introduced: "Introduced",
  resolved: "Resolved",
  still_failing: "Still failing",
  passed: "Passed",
  insufficient: "Insufficient evidence",
  not_applicable: "Not applicable",
  added: "Check added",
  removed: "Check removed",
  changed: "Check changed",
  incomparable: "Incomparable",
  failed: "Failed",
  missing: "Missing",
};
const methods = {
  identical_behavior: "Equivalent deployments",
  matched_runs: "Matched traffic patterns",
};
const verdicts = {
  regression: "Regression",
  excluded: "Regression excluded",
  no_regression_observed: "No regression observed",
  inconclusive: "Inconclusive",
};

// Multiple streams may enter the same route with different timeouts.
// Keep their names short when the route alone identifies the stream.
export function labelStreams(streams) {
  const counts = new Map();
  for (const w of streams) counts.set(w.route_id, (counts.get(w.route_id) || 0) + 1);
  return streams.map((w) => ({
    ...w,
    label: counts.get(w.route_id) > 1 ? w.route + " [" + w.id + "]" : w.route,
  }));
}

export function pairedCheck(contents, check) {
  const { graph, report } = contents;
  const { paired, scenario } = report;
  const { route_id, rule } = report.objectives[check.name];
  const actor = graph.nodes.find((a) => a.route_ids.includes(route_id));
  const target = actor.routes[actor.route_ids.indexOf(route_id)];
  const { before, after, status, method, witness } = check;
  const selected = witness != null && witness === paired.selected;
  const facts = [];
  const fact = (label, right) => facts.push({ label, left: "", right });
  const input = contents.raw?.invariants?.invariants?.find((r) => r.name === check.name);
  const latency = rule.check.latency;
  const counts = rule.check.attempts != null;
  const metric = latency
    ? input?.percentile
      ? "p" + input.percentile + " latency"
      : "Latency"
    : counts
      ? "Attempts"
      : "Failed attempts";
  const bar = (name, w) => ({
    name,
    caption: latency
      ? w.latency_ms == null
        ? "No observation"
        : num(w.latency_ms) + " ms"
      : counts
        ? num(w.attempts)
        : num(w.failures) + " of " + num(w.attempts) + " failed",
    value: latency ? (w.latency_ms ?? 0) : counts ? w.attempts : w.failures,
  });
  const bars = after && before ? [bar("Pinned", before), bar("Proposed", after)] : [];
  if (!latency && check.timeline?.length) {
    for (const point of check.timeline) {
      const interval = num(point.start_ms) + "–" + num(point.end_ms) + " ms";
      for (const [label, side] of [
        ["Pinned", "before"],
        ["Proposed", "after"],
      ]) {
        const sample = { attempts: point[side + "_attempts"], failures: point[side + "_failures"] };
        const item = bar(interval + " · " + label, sample);
        if (!sample.attempts) item.caption = "No attempts";
        bars.push(item);
      }
    }
  }
  const limit =
    rule.check.success != null
      ? "Success ≥ " + num(rule.check.success / 10000) + "%"
      : latency && !input
        ? metric
        : metric + " ≤ " + (latency ? input.max : num(rule.check.attempts ?? rule.check.failures));
  let summary = limit + " · " + scenario + " · ";
  if (after) summary += num(after.start_ms) + "–" + num(after.end_ms) + " ms";
  else summary += input ? input.window + " windows" : "No comparable window";
  const scope = omissions(report.calibration, graph);
  if (scope) fact("Scope", scope);
  fact("Method", methods[method] ?? method);
  if (check.observed_runs != null) {
    fact(
      "Matched runs",
      num(check.observed_runs) + " with observations · " + num(check.insufficient_runs) + " insufficient",
    );
    fact(
      "Regressions",
      num(check.regressions - check.targeted_regressions) +
        " representative · " +
        num(check.targeted_regressions) +
        " targeted · " +
        num(check.worsened_runs) +
        " worse · " +
        num(check.recovered_runs) +
        " recovered",
    );
  }
  if (witness != null) {
    const run = report.calibration?.runs?.find((r) => r.id === witness);
    const label = run ? patternName(run) : witness;
    fact("Example", label + (selected ? " · in this recording" : " · separate replay"));
    if (selected) {
      const reasons = Object.entries(report.routes[target].reasons);
      if (reasons.length)
        fact(
          "Failures across this run",
          reasons.map(([k, n]) => num(n) + " " + k.replaceAll("_", " ")).join(" · "),
        );
    }
  }
  return { verdict: verdicts[status] ?? status, target, summary, bars, metric, facts, inspect: selected };
}

export function pairedOverview(report) {
  const { checks, comparison } = report.paired;
  const keys = new Set(Object.values(report.objectives).map((objective) => objective.key));
  const builtins = comparison.filter((row) => !keys.has(row.key));
  const regressions = checks.filter((c) => c.status === "regression").length;
  const unresolved = checks.filter((c) => c.status === "inconclusive").length;
  const introduced = builtins.filter((row) => row.change === "introduced").length;
  const parts = [];
  if (regressions) parts.push(num(regressions) + (regressions === 1 ? " regression" : " regressions"));
  if (introduced) parts.push(num(introduced) + (introduced === 1 ? " new finding" : " new findings"));
  if (unresolved) parts.push(num(unresolved) + " inconclusive");
  const label =
    parts.join(" · ") ||
    (!checks.length
      ? "No route objectives"
      : checks.every((c) => c.status === "excluded")
        ? "Route regressions excluded"
        : "No regression observed");
  const partial = report.calibration?.omitted_routes?.length;
  return {
    builtins,
    label: partial ? "Partial · " + label : label,
    alert: !!partial || regressions + introduced > 0,
  };
}

export function pairedSummary(contents, dialog, render, inspect, pause, anchor, timing, recording) {
  const { report } = contents;
  const { checks, selected } = report.paired;
  const { builtins, label, alert } = pairedOverview(report);
  const summary = document.createElement("button");
  summary.id = "paired-summary";
  summary.textContent = label;
  summary.classList.toggle("alert", alert);
  summary.title = "View results against the pinned deployment";
  summary.onclick = () => {
    pause();
    const close = document.createElement("button");
    close.textContent = "Close";
    close.onclick = () => dialog.close();
    const choices = document.createElement("select");
    choices.setAttribute("aria-label", "Paired objective");
    const rows = [...checks].sort((a, b) => {
      const rank = (x) =>
        x.witness != null && x.witness === selected
          ? 0
          : x.status === "regression"
            ? 1
            : x.status === "inconclusive"
              ? 2
              : 3;
      return rank(a) - rank(b);
    });
    for (const check of rows)
      choices.add(new Option(check.name + " · " + verdicts[check.status], check.name));
    if (builtins.length || !rows.length) choices.add(new Option("Built-in findings in this recording", ""));
    const details = document.createElement("section");
    const show = async () => {
      const check = rows[choices.selectedIndex];
      if (!check) {
        details.innerHTML = render(35, {
          verdict: "Built-in findings",
          target: report.scenario,
          summary: builtins.length
            ? "Pinned → proposed, in this recording"
            : "No built-in findings in this recording.",
          bars: [],
          metric: "",
          inspect: false,
          facts: builtins.map(({ key, before, after, change }) => ({
            label: key,
            left: "",
            right: labels[before] + " → " + labels[after] + " · " + labels[change],
          })),
        });
        return;
      }
      const model = pairedCheck(contents, check);
      details.innerHTML = render(35, model);
      const replay = details.querySelector("#inspect-pair");
      if (!replay && check.witness) {
        const jump = document.createElement("button");
        jump.textContent = "Show this run in traffic patterns";
        jump.onclick = () => {
          dialog.close();
          timing(check.witness);
        };
        details.append(jump);
      }
      if (!replay) return;
      // The first failure in a recording may be a child call, a different
      // request, or outside this objective's window entirely.
      replay.disabled = true;
      replay.textContent = "Locating recorded example…";
      const from = check.after.start_ms;
      let event;
      try {
        const rule = report.objectives[check.name].rule.check;
        if (check.after.failures > 0 && (rule.failures != null || rule.success != null))
          ({ event } = await recording.query("paired_failure", { id: recording.run.id, name: check.name }));
      } catch (error) {
        replay.title = error.message;
      }
      if (!replay.isConnected) return;
      replay.disabled = false;
      replay.textContent = event ? "Inspect recorded example" : "Inspect window start";
      replay.onclick = () => {
        dialog.close();
        inspect(model.target.split(".")[0], event?.tick_ms ?? from, model.target, event?.root);
      };
    };
    choices.onchange = show;
    dialog.className = "paired";
    dialog.replaceChildren(close, choices, details);
    show();
    dialog.showModal();
  };
  anchor.after(summary);
}
