// Adapt recorded inputs and observations for the typed comparison view.
import { operationName, matches as matchesInput } from "./display.js";
import { durationPs, ms, onGrid, timeText } from "./timing.js";
import { omissions } from "./patterns.js";
import { labels } from "./evidence.js";

// Match declarations by identity so inserting a service doesn't relabel its neighbors.
const identities = {
  actors: "id",
  routes: "id",
  operations: "id",
  connections: "target",
};
const keys = (left, right) => [...new Set([...Object.keys(left), ...Object.keys(right)])];
const display = (x) =>
  x === undefined
    ? "—"
    : typeof x === "number"
      ? timeText(x)
      : typeof x === "object"
        ? JSON.stringify(x)
        : String(x);
const item = (id, label, note = "", value = "", bad = false) => ({ id: String(id), label, note, value, bad });

// Event labels are for display. Only experiments.compare determines comparability.
function equal(a, b) {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((v, i) => equal(v, b[i]));
  return !Array.isArray(b) && keys(a, b).every((key) => equal(a[key], b[key]));
}

function interval(start, end) {
  const seconds = start % 1000 === 0 && end % 1000 === 0;
  const div = seconds ? 1000 : 1;
  return display(start / div) + "–" + display(end / div) + (seconds ? " s" : " ms");
}

function effect(event) {
  if (event.extra_ms != null) return "+" + display(+event.extra_ms) + " ms delay";
  if (event.latency_multiplier != null) return "×" + display(+event.latency_multiplier) + " latency";
  if (event.workers != null)
    return display(+event.workers) + (+event.workers === 1 ? " worker" : " workers") + " per replica";
  return (
    display(+event.unavailable_replicas) +
    (+event.unavailable_replicas === 1 ? " replica" : " replicas") +
    " unavailable"
  );
}

function eventSummary(events, total) {
  if (!events.length) return [total ? "No matching event" : "No events", "", false];
  const start = Math.min(...events.map((e) => e.start));
  const end = Math.max(...events.map((e) => e.end));
  const span = interval(start, end);
  const count = display(events.length) + " events";
  const singleWindow = events.every((e) => e.start === start && e.end === end);
  if (events.every((e) => e.extra_ms != null)) {
    const times = events.map((e) => Number(e.extra_ms));
    const low = Math.min(...times),
      high = Math.max(...times);
    const amount = "+" + display(low) + (low === high ? "" : " to +" + display(high)) + " ms";
    return [amount, (singleWindow ? "" : count + " · ") + span, true];
  }
  if (singleWindow && events.every((e) => effect(e) === effect(events[0])))
    return [effect(events[0]), span, false];
  return [count, span, false];
}

function eventChanges(c, a, b) {
  const none = { schedule: null, events: [] };
  const scenario = c.before.scenario;
  if (c.same_workload !== false || !scenario || scenario !== c.after.scenario) return none;
  function read(record) {
    const doc = record.raw?.scenarios;
    const active = doc?.scenarios?.find((s) => s.name === scenario);
    if (!active?.duration || !Array.isArray(active.workload)) return null;
    const { events = [] } = active;
    const actors = new Map(record.resolved.actors.map((x) => [x.name, x.id]));
    const byStart = new Map();
    for (const e of events) {
      const start = ms(e.at);
      byStart.set(JSON.stringify([actors.get(e.target) ?? e.target, String(durationPs(e.at))]), {
        ...e,
        start,
        end: onGrid(start + ms(e.duration)),
      });
    }
    return { byStart };
  }
  const l = read(a),
    r = read(b);
  if (!l || !r) return none;
  const changed = [];
  for (const key of new Set([...l.byStart.keys(), ...r.byStart.keys()])) {
    const left = l.byStart.get(key),
      right = r.byStart.get(key);
    if (equal(left, right)) continue;
    const { target, start } = left ?? right;
    changed.push({ target, start, left, right });
  }
  if (!changed.length) return none;
  changed.sort((a, b) => a.start - b.start || a.target.localeCompare(b.target));
  const targets = [...new Set(changed.map((e) => e.target))];
  const label = targets.length === 1 ? targets[0] : "Events · " + display(targets.length) + " services";
  const subjects = targets.length === 1 ? "" : targets.sort().join(", ");
  const lefts = changed.map((e) => e.left).filter(Boolean);
  const rights = changed.map((e) => e.right).filter(Boolean);
  const [left, left_note, left_delay] = eventSummary(lefts, l.byStart.size);
  const [right, right_note, right_delay] = eventSummary(rights, r.byStart.size);
  const describe = (e) => (e ? effect(e) + " · " + interval(e.start, e.end) : "—");
  const events = changed.map((e) => ({ label: e.target, left: describe(e.left), right: describe(e.right) }));
  const detailed =
    subjects.length > 120 || events.some((e) => e.left !== events[0].left || e.right !== events[0].right);
  return {
    schedule: {
      label,
      targets: subjects.length > 120 ? "See event details" : subjects,
      left,
      left_note,
      left_delay,
      right,
      right_note,
      right_delay,
    },
    events: detailed ? events : [],
  };
}

// Key connections by the target actor's persistent ID. Keep the names
// supplied in each source for human-readable labels.
function sceneSettings({ actors }) {
  const ids = new Map(actors.map((a) => [a.name, a.id]));
  return {
    actors: actors.map(({ name, routes, operations, connections, ...actor }) => ({
      ...actor,
      routes: routes?.map(({ endpoint_name, ...v }) => v) ?? [],
      operations: operations?.map(({ operation_name, ...v }) => v) ?? [],
      connections: connections?.map((link) => ({ ...link, target: ids.get(link.target) })) ?? [],
    })),
  };
}

function changes(left, right) {
  const rows = [];
  const actors = new Map([...left.actors, ...right.actors].map((a) => [a.id, a]));
  function walk(a, b, path, key, owner) {
    if (a === b) return;
    if (Array.isArray(a) && Array.isArray(b)) {
      const field = Object.hasOwn(identities, key) && identities[key];
      const index = (list) =>
        new Map(
          list.map((v) => [key === "connections" ? JSON.stringify([v.target, v.protocol]) : v?.[field], v]),
        );
      const l = index(a),
        r = index(b);
      if (field && !l.has(undefined) && !r.has(undefined) && l.size === a.length && r.size === b.length) {
        for (const id of new Set([...l.keys(), ...r.keys()])) {
          const prefix = key === "connections" ? " → " : key === "actors" ? "" : ".";
          const entity =
            key === "actors" || key === "connections"
              ? actors.get(key === "connections" ? JSON.parse(id)[0] : id)
              : owner?.[key]?.find((v) => v.id === id);
          const label = entity?.name ?? entity?.operation_name ?? entity?.endpoint_name ?? id;
          walk(
            l.get(id),
            r.get(id),
            path + prefix + label + (key === "connections" ? " · " + JSON.parse(id)[1] : ""),
            "",
            entity,
          );
        }
        return;
      }
    }
    if (a && b && typeof a === "object" && typeof b === "object" && !Array.isArray(a) && !Array.isArray(b)) {
      for (const k of keys(a, b)) {
        const name =
          Object.hasOwn(identities, k) && Array.isArray(a[k]) && Array.isArray(b[k])
            ? path
            : [path, k.replaceAll("_", " ")].filter(Boolean).join(" · ");
        walk(a[k], b[k], name, k, owner);
      }
    } else if (JSON.stringify(a) !== JSON.stringify(b)) {
      rows.push({ label: path, left: display(a), right: display(b) });
    }
  }
  walk(sceneSettings(left), sceneSettings(right), "", "");
  return rows;
}

function routePairs(c, a, b) {
  const entries = new Set([...a.graph.workload, ...b.graph.workload].map((w) => w.route_id));
  const addedEntries = new Set(b.graph.workload.map((w) => w.route));
  const removedEntries = new Set(a.graph.workload.map((w) => w.route));
  const common = Object.entries(c.routes).map(([name, v]) => ({
    name,
    left: a.report.routes[v.before_name ?? name],
    right: b.report.routes[name],
    delta: v.failures.delta,
    entry: entries.has(v.route_id),
  }));
  common.sort(
    (x, y) =>
      Math.abs(y.delta) - Math.abs(x.delta) ||
      Number(y.entry) - Number(x.entry) ||
      Math.abs(y.right.failures) - Math.abs(x.right.failures) ||
      y.right.attempts - x.right.attempts,
  );
  return [
    ...common,
    ...c.added_routes.map((name) => ({
      name,
      left: null,
      right: b.report.routes[name],
      delta: null,
      entry: addedEntries.has(name),
    })),
    ...c.removed_routes.map((name) => ({
      name,
      left: a.report.routes[name],
      right: null,
      delta: null,
      entry: removedEntries.has(name),
    })),
  ].map((r) => {
    const id = r.name.split(".")[0];
    return { ...r, service: id, operation: operationName(r.name) };
  });
}

function relatedPeak(peaks, route, graph, scenario) {
  const actor = (p) => p.name.replace(/-\d+$/, "");
  const own = peaks.find((p) => actor(p) === route?.split(".")[0]);
  if (own || !route || !peaks.length) return own ?? peaks[0] ?? null;
  const dependencies = new Set(
    graph.edges
      .filter((e) =>
        e.calls.some((c) => c.source_route === route && c.scenario === scenario && c.probability_ppm !== 0),
      )
      .map((e) => e.target),
  );
  return peaks.find((p) => dependencies.has(actor(p))) ?? peaks[0];
}

function peaks(a, b) {
  function samples({ report, resolved }) {
    const ids = new Map(resolved.actors.map((actor) => [actor.name, actor.id]));
    return new Map(
      Object.entries(report.peak_connections).map(([name, open]) => {
        const db = name.replace(/-\d+$/, "");
        const replica = name.slice(db.length);
        const limit = report.database_capacity?.[db]?.per_replica_limit ?? null;
        return [JSON.stringify([ids.get(db) ?? db, replica]), { name, open, limit }];
      }),
    );
  }
  const left = samples(a),
    right = samples(b);
  const ratio = (v) => (v?.limit ? v.open / v.limit : 0);
  return [...new Set([...left.keys(), ...right.keys()])]
    .map((key) => ({
      name: (right.get(key) ?? left.get(key)).name,
      left: left.get(key) ?? null,
      right: right.get(key) ?? null,
    }))
    .sort((x, y) => ratio(y.right) - ratio(x.right) || ratio(y.left) - ratio(x.left));
}

function checks(c, a, b) {
  function evidence(run, outcome, key, report) {
    const summary = run + " · " + labels[outcome] + (key ? " · " + key : "");
    const v = key && report.violations[key];
    if (!v) return summary;
    const when = v.first_ms == null ? "configuration" : "first at " + display(v.first_ms) + " ms";
    return (
      summary +
      "\n" +
      when +
      " · " +
      display(v.occurrences) +
      (v.occurrences === 1 ? " occurrence" : " occurrences") +
      "\n" +
      v.evidence
    );
  }
  return c.checks
    .filter((row) => row.change !== "passed")
    .map(({ key, before_key, after_key, before, after, change }) => {
      const note = [
        evidence("Baseline", before, before_key, a.report),
        evidence("Selected", after, after_key, b.report),
      ].join("\n\n");
      return item(key, key.replace(" -> ", " → "), note, labels[change], after === "failed");
    })
    .sort((a, b) => Number(b.bad) - Number(a.bad));
}

export async function comparison({
  render,
  query,
  run,
  before,
  library,
  contents,
  root,
  select,
  open,
  selectedRoute,
}) {
  if (before == null) {
    root.innerHTML = render(5, {
      title: "Compare runs",
      intro: "Build a second run to compare its results with this recording.",
      sections: [{ title: "", action: "edit", rows: [item("scene", "Build a run")] }],
    });
    return;
  }
  const [c, a] = await Promise.all([query("compare", { before }), query("open", { id: before })]);
  const b = contents;
  const notes = (key) => {
    const from = new Set(a.report[key]);
    const to = new Set(b.report[key]);
    return [...new Set([...from, ...to])].map((text) =>
      item("", text, "", from.has(text) ? (to.has(text) ? "Both runs" : "Baseline only") : "Selected only"),
    );
  };
  const routes = routePairs(c, a, b);
  const settings = changes(a.resolved, b.resolved);
  const schedule = eventChanges(c, a, b);
  const records = {
    windows: (c.window_changes ?? []).map(({ key, start_ms, end_ms, change }) =>
      item("", key, interval(start_ms, end_ms), labels[change], change === "introduced"),
    ),
    events: schedule.events,
    settings,
    peaks: peaks(a, b),
    checks: checks(c, a, b),
    gaps: notes("insufficient"),
    skipped: notes("inapplicable"),
    routes,
  };
  const names = {
    windows: "Changed objective windows",
    events: "Scheduled event changes",
    settings: "Changed settings",
    peaks: "Database peaks",
    checks: "Check comparisons",
    gaps: "Insufficient evidence",
    skipped: "Inapplicable checks",
    routes: "All routes",
  };
  // Stay on the investigated route even when another route has a larger delta.
  const highlight =
    routes.find((r) => r.name === selectedRoute && r.right) ??
    routes.find((r) => r.entry && r.delta !== null && r.delta !== 0) ??
    routes.find((r) => r.delta !== null && (r.delta !== 0 || r.entry));
  const label = (r) =>
    library.runs.some((v) => v.id !== r.id && v.name === r.name) ? r.name + " · #" + (r.id + 1) : r.name;
  const visible = records.settings.filter((s) => s.left.length + s.right.length < 100).slice(0, 2);
  if (!visible.length && records.settings.length) {
    visible.push({ label: "Changed settings", left: "", right: display(records.settings.length) });
  }
  const model = {
    baselines: library.runs.filter((r) => r.id !== run.id).map((r) => item(r.id, label(r))),
    before: String(before),
    selected: label(run),
    matched: c.matched,
    qualification: [
      c.qualification,
      ...[a, b].flatMap((side, i) => {
        const scope = omissions(side.report.calibration, side.graph);
        return scope ? [(i ? "Selected" : "Baseline") + " · " + scope] : [];
      }),
    ].join(" · "),
    schedule: schedule.schedule,
    events: [],
    requests: c.requests,
    failures: c.failed_requests,
    new_failures: c.new_failures ?? null,
    recoveries: c.recoveries ?? null,
    windows: [],
    features: visible,
    setting_count: records.settings.length,
    saturation: relatedPeak(records.peaks, highlight?.name, b.graph, c.after.scenario),
    highlight: highlight ?? null,
    violations: {
      before: Object.keys(a.report.violations).length,
      after: Object.keys(b.report.violations).length,
    },
    warnings: records.checks.slice(0, 3),
    insufficient: records.gaps.length,
    pages: [],
    settings: [],
    peaks: [],
    checks: [],
    gaps: [],
    skipped: [],
    routes: [],
  };
  const limit = 20;
  const page = (key, rows, offset) => {
    model[key] = rows.slice(offset, offset + limit);
    return {
      key,
      title: names[key],
      total: records[key].length,
      count: rows.length,
      offset,
      end: offset + model[key].length,
    };
  };
  for (const [key, rows] of Object.entries(records)) {
    if (
      !rows.length ||
      (key === "settings" && rows.length === visible.length && rows[0] === visible[0]) ||
      (key === "peaks" && rows.length === 1) ||
      (key === "checks" && rows.length <= model.warnings.length)
    )
      continue;
    model.pages.push(page(key, rows, 0));
  }
  root.innerHTML = render(16, model);
  const control = root.querySelector("[aria-label=Baseline]");
  control.onchange = () => select(Number(control.value));
  root.querySelector("[data-replay=baseline]").onclick = () => open(before);
  root.querySelector("[data-replay=selected]").onclick = () => open(run.id);
  for (const box of root.querySelectorAll("[data-list]")) {
    const key = box.dataset.list;
    const search = box.querySelector("[type=search]");
    const changesOnly = box.querySelector("[type=checkbox]");
    const selector = "[data-list=" + key + "] .results";
    const index = model.pages.findIndex((p) => p.key === key);
    const searchable = records[key].map((r) =>
      [r.name, r.label, r.note, r.id, ...(key === "events" ? [r.left, r.right] : [])]
        .filter(Boolean)
        .join(" "),
    );
    let matches = records[key];
    function refresh(offset) {
      model.pages[index] = page(key, matches, offset);
      const template = document.createElement("template");
      template.innerHTML = render(16, model);
      box.querySelector(".results").replaceWith(template.content.querySelector(selector));
    }
    box.oninput = () => {
      const q = search.value.toLowerCase().trim();
      matches = records[key].filter(
        (r, i) =>
          matchesInput(searchable[i], q) &&
          (!changesOnly?.checked ||
            r.delta !== 0 ||
            r.left.attempts !== r.right.attempts ||
            r.left.p99_ms !== r.right.p99_ms),
      );
      refresh(0);
    };
    box.onclick = (e) => {
      const step = Number(e.target.closest("[data-move]")?.dataset.move);
      if (!step) return;
      refresh(model.pages[index].offset + step * limit);
      const next =
        box.querySelector("[data-move='" + step + "']:enabled") || box.querySelector("[data-move]:enabled");
      next?.focus();
    };
  }
}
