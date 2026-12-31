// Display the engine's matched outcomes. Every replay carries an opaque run ID.
const num = (n) => (n == null ? "—" : n.toLocaleString("en-US", { maximumFractionDigits: 9 }));
const words = (s) => s.replaceAll("_", " ");
const title = (s) => words(s[0].toUpperCase() + s.slice(1));
const describe = (x) => (x.targeted ? "Gap " + num(x.burst_gap_ms) + " ms" : "Run " + (x.repetition + 1));
export const patternName = (x) => title(x.pattern) + " · " + describe(x) + " · Model " + (x.model + 1);
const add = (root, tag, text = "", cls = "") => {
  const el = document.createElement(tag);
  el.textContent = text;
  if (cls) el.className = cls;
  root.append(el);
  return el;
};

export function omissions(calibration, graph) {
  const omitted = calibration?.omitted_routes;
  if (!omitted?.length) return "";
  const names = new Map(graph.nodes.flatMap((x) => x.route_ids.map((id, i) => [id, x.routes[i]])));
  return "Partial simulation · excluded routes: " + omitted.map((id) => names.get(id) ?? id).join(", ");
}

export function patternRows(c) {
  const groups = new Map();
  for (const x of c.runs) {
    if (!groups.has(x.pattern)) groups.set(x.pattern, []);
    groups.get(x.pattern).push(x);
  }
  return [...groups].map(([pattern, runs]) => {
    const low = Math.min(...runs.map((r) => r.failed_requests));
    const high = Math.max(...runs.map((r) => r.failed_requests));
    return { pattern, runs, range: low === high ? num(low) : num(low) + "–" + num(high) };
  });
}

function describeModel(container, model, { report, graph, resolved }) {
  const { assumptions: a, checks } = model;
  const details = add(container, "details");
  const paired = !!report.paired;
  const curve = model.proposed_curve ?? a.curve;
  const correlation = model.proposed_correlation ?? a.correlation;
  const proposal = title(curve) + " · " + words(correlation);
  add(details, "summary", "Timing model · " + (paired ? "Proposed · " : "") + proposal);
  const names = new Map(graph.nodes.flatMap((x) => x.route_ids.map((id, i) => [id, x.routes[i]])));
  details.ontoggle = () => {
    if (!details.open || details.childElementCount > 1) return;
    if (paired) add(details, "h3", "Baseline assumptions");
    for (const source of [a, ...model.additional_sources]) {
      add(
        details,
        "p",
        title(source.source) +
          (source.pattern ? " · " + title(source.pattern) : "") +
          " · " +
          words(source.curve) +
          " · " +
          words(source.correlation) +
          " · " +
          source.dispatch_percent +
          "% before dispatch" +
          (source.sequential_route ? " · Sequential calls from " + names.get(source.sequential_route) : ""),
      );
    }
    for (const id of model.incomplete_routes) add(details, "p", names.get(id) + " · incomplete fit", "gold");
    const bounds = report.calibration.timeout_bounds;
    if (bounds.length) add(details, "h3", paired ? "Proposed timeout bounds" : "Timeout bounds");
    for (const {
      route,
      timeout_ms,
      response_at_or_after_ppm: [low, high],
    } of bounds) {
      const percent = (n) => (n / 10000).toLocaleString("en-US", { maximumFractionDigits: 4 }) + "%";
      const range = low === high ? percent(low) : percent(low) + "–" + percent(high);
      add(details, "p", route + " · " + range + " at or above the " + num(timeout_ms) + " ms timeout");
    }
    add(details, "h3", paired ? "Baseline measurements and fit" : "Measurements and fit");
    for (const [route, check] of Object.entries(checks)) {
      const line = add(details, "p");
      add(line, "b", route + " · ");
      line.append(
        num(check.observations) +
          " observed · " +
          num(check.censored) +
          " censored · " +
          num(check.failed) +
          " failed",
      );
      add(
        line,
        "span",
        check.anchors.map((x) => x.percentile + " " + num(x.measured_ms) + " ms").join("  ·  "),
      );
    }
    if (paired && model.proposed_curve != null) {
      add(details, "h3", "Proposed measurements");
      for (const actor of resolved.actors) {
        for (const route of [...(actor.routes ?? []), ...(actor.operations ?? [])]) {
          const line = add(details, "p");
          add(line, "b", actor.name + "." + (route.endpoint_name ?? route.operation_name));
          const anchors = Object.entries(route.latency_ms).map(([rank, t]) => rank + " " + num(t) + " ms");
          add(line, "span", anchors.join("  ·  "));
        }
      }
    }
  };
}

export function inspectPatterns(dialog, contents, query, open, initialId) {
  const { report, graph } = contents;
  const c = report.calibration,
    recorded = c.runs[c.selected_run];
  const paired = report.paired;
  dialog.className = "patterns";
  dialog.replaceChildren();
  const header = add(dialog, "header");
  const description = add(header, "div");
  add(description, "h1", "Traffic patterns");
  add(
    description,
    "p",
    title(c.classification) +
      " · " +
      num(c.runs.length) +
      " runs · " +
      num(c.models.length) +
      " timing models",
  );
  const scope = omissions(c, graph);
  if (scope) add(description, "p", scope, "gold");
  const close = add(header, "button", "Close", "ghost");
  close.onclick = () => dialog.close();
  const main = add(dialog, "div", "", "pattern-grid");
  const list = add(main, "div");
  const filter = add(list, "select");
  filter.setAttribute("aria-label", "Traffic pattern");
  filter.add(new Option("All traffic patterns", ""));
  const groups = patternRows(c);
  for (const { pattern, runs, range } of groups)
    filter.add(
      new Option(title(pattern) + " · " + num(runs.length) + " runs · " + range + " failed", pattern),
    );
  const legend = add(list, "div", "", "pattern-key");
  add(legend, "b", scope ? "Failures on included routes" : "Failed requests");
  if (paired) add(legend, "span", "Pinned", "old");
  add(legend, "span", paired ? "Proposed" : "Simulated", "new");
  const rows = add(list, "div", "", "pattern-list");
  const detail = add(main, "div", "", "pattern-detail");
  const scale = Math.max(1, ...c.runs.flatMap((x) => [x.failed_requests, x.baseline_failed_requests ?? 0]));
  let selected = c.runs.find((r) => r.id === initialId) ?? recorded,
    pending;
  const show = (x) => {
    if (pending) return;
    selected = x;
    detail.replaceChildren();
    for (const button of rows.children) button.setAttribute("aria-pressed", button.dataset.id === x.id);
    add(detail, "h2", patternName(x));
    add(detail, "p", num(x.requests) + (scope ? " included requests" : " incoming requests"));
    if (scope) add(detail, "p", scope, "gold");
    add(
      detail,
      "h1",
      (paired ? num(x.baseline_failed_requests) + " → " : "") + num(x.failed_requests) + " failed",
    );
    if (paired) {
      const deltas = add(detail, "div", "", "pattern-delta");
      for (const [name, value] of [
        ["New failures", x.new_failures],
        ["Recoveries", x.recoveries],
        ["Net change", x.net_failures],
      ]) {
        const cell = add(deltas, "div");
        add(cell, "span", name);
        add(cell, "strong", num(value));
      }
    }
    const recordedHere = recorded.id === x.id;
    const replay = add(detail, "button", recordedHere ? "Return to map" : "Replay this run", "primary");
    const status = add(detail, "p");
    status.role = "status";
    replay.onclick = async () => {
      if (recordedHere) return dialog.close();
      if (pending) {
        await query("cancel", { ticket: pending });
        status.textContent = "Cancelling replay…";
        return;
      }
      pending = crypto.randomUUID();
      filter.disabled = close.disabled = true;
      rows.inert = true;
      status.textContent = "Recreating this recording…";
      replay.textContent = "Cancel replay";
      try {
        const { id } = await query("replay", { run_id: x.id, ticket: pending });
        dialog.close();
        await open(id);
      } catch (error) {
        status.textContent = error.message;
      } finally {
        pending = null;
        filter.disabled = close.disabled = rows.inert = false;
        replay.textContent = "Replay this run";
      }
    };
    const facts = Object.entries(x.violations);
    if (facts.length) add(detail, "h3", "Findings");
    for (const [name, f] of facts) {
      const line = add(detail, "p");
      add(line, "b", name);
      if (f.first_ms != null) line.append(" · first at " + num(f.first_ms) + " ms");
      add(line, "span", f.evidence);
    }
    if (x.insufficient.length) add(detail, "p", x.insufficient.join(" · "), "gold");
    if (x.checks.length) {
      const checks = add(detail, "details");
      add(checks, "summary", "Checks · " + num(x.checks.length));
      for (const y of x.checks)
        add(checks, "p", y.key + " · " + words(y.before) + " → " + words(y.after) + " · " + words(y.change));
    }
    const series = c.representative?.find((s) => s.model === x.model && s.pattern === x.pattern);
    if (series) {
      add(detail, "h3", "Representative runs");
      add(
        detail,
        "p",
        num(series.violations) +
          " of " +
          num(series.repetitions) +
          " runs with findings · " +
          num(series.incomplete) +
          " incomplete",
      );
      if (series.paired_repetitions)
        add(
          detail,
          "p",
          "Net failures per run · " + num(series.min_net_failures) + " to " + num(series.max_net_failures),
        );
    }
    if (x.targeted)
      add(detail, "p", "This run tests a specific arrival gap and is separate from the representative runs.");
    describeModel(detail, c.models[x.model], contents);
    if (x.id === recorded.id) {
      for (const proof of Object.values(paired?.worker_bounds ?? {})) {
        const actor = graph.nodes.find((a) => a.actor_id === proof.actor_id)?.id;
        add(
          detail,
          "p",
          actor +
            " · at most " +
            num(proof.maximum_arrivals) +
            " arrivals per " +
            num(proof.maximum_hold_ms) +
            " ms · " +
            num(proof.guaranteed_free_workers) +
            " workers guaranteed free in this run",
        );
      }
    }
  };
  const refresh = () => {
    rows.replaceChildren();
    for (const { pattern, runs } of groups) {
      if (filter.value && filter.value !== pattern) continue;
      for (const x of runs) {
        const button = add(rows, "button");
        button.dataset.id = x.id;
        button.title = patternName(x);
        add(button, "span", patternName(x) + (x === recorded ? " · on map" : ""));
        const bar = (n, cls) => {
          const line = add(button, "div", "");
          const fill = add(line, "i", "", cls);
          fill.style.width = (100 * n) / scale + "%";
          add(line, "b", num(n));
        };
        if (paired) bar(x.baseline_failed_requests, "old");
        bar(x.failed_requests, "new");
        button.onclick = () => show(x);
      }
    }
    show(
      filter.value && filter.value !== selected.pattern
        ? groups.find((g) => g.pattern === filter.value).runs[0]
        : selected,
    );
    rows.querySelector('[aria-pressed="true"]')?.scrollIntoView({ block: "nearest" });
  };
  filter.onchange = refresh;
  if (c.skipped_runs || c.untested_models || c.rejected.length) {
    const details = add(dialog, "details");
    add(
      details,
      "summary",
      num(c.skipped_runs) +
        " skipped runs · " +
        num(c.untested_models) +
        " untested models · " +
        num(c.rejected.length) +
        " rejected models",
    );
    for (const { reason } of c.rejected) add(details, "p", reason);
  }
  dialog.oncancel = (e) => {
    if (pending) e.preventDefault();
  };
  dialog.showModal();
  refresh();
}
