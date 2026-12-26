// One editable copy per recording, kept only while this tab stays open.
// Model changes are reversible. The recorded inputs are never mutated.
import { displayText, operationName, cityName } from "./display.js";
import { add, blank, change, describe, label } from "./fields.js";
import { mapDraft, mountMap, ms } from "./layout.js";
const documents = ["scene", "scenarios", "invariants"];
const actors = ["scene", "actors"],
  rules = ["invariants", "invariants"];
const $ = (s) => document.querySelector(s);
const drafts = new Map();
const at = (t, path) => path.reduce((v, k) => v?.[k], t);
const pretty = (s) => s[0].toUpperCase() + s.slice(1).replaceAll("_", " ");
const n = (v) => Number(v).toLocaleString("en-US");
const node = (tag, text, cls = "") => {
  const el = document.createElement(tag);
  el.className = cls;
  el.textContent = displayText(text);
  return el;
};
function button(text, op, key = "") {
  const b = node("button", text);
  b.dataset.op = op;
  b.dataset.k = key;
  return b;
}
function download(name, text) {
  const a = node("a", "");
  a.download = name;
  a.href = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 30000);
}
function sentence(r) {
  switch (r.metric) {
    case "latency":
      return "Successful p" + r.percentile + " ≤ " + r.max;
    case "success_rate":
      return "Success rate ≥ " + r.min;
    case "attempts":
      return "Attempts ≤ " + r.max;
    case "failures":
      return "Failures ≤ " + r.max;
    default:
      return "Choose a metric";
  }
}
function lines(s) {
  const scenario = s.tree.scenarios.scenarios[s.index];
  const duration = ms(scenario?.duration);
  const rows = [];
  const groups =
    s.mode === "Invariants"
      ? { invariants: s.tree.invariants.invariants }
      : {
          workload: scenario?.workload,
          events: scenario?.events,
          journeys: scenario?.journeys,
        };
  for (const [key, items] of Object.entries(groups))
    for (const [i, r] of (items || []).entries()) {
      const begin = ms(r.start || r.at);
      const x = duration ? Math.min(1000, Math.round((begin / duration) * 1000)) : 0;
      const w = r.duration && duration ? Math.round((ms(r.duration) / duration) * 1000) : 1000 - x;
      const lane = {
        action: key,
        index: i,
        name: r.journey || r.target || r.entry || "",
        caption: "",
        value: "",
        from: x,
        width: Math.max(1, Math.min(w, 1000 - x)),
        selected: s.path.includes(key) && s.path[s.path.lastIndexOf(key) + 1] === i,
      };
      if (key === "workload") lane.value = typeof r.rps === "object" ? "Variable rate" : n(r.rps) + " req/s";
      if (key === "events")
        lane.value = r.extra_ms
          ? "+" + r.extra_ms + " ms"
          : r.latency_multiplier
            ? "×" + r.latency_multiplier + " latency"
            : r.workers
              ? r.workers + " workers"
              : r.unavailable_replicas + " down";
      if (key === "journeys") {
        lane.caption = (r.calls || []).map((c) => c.target).join(", ") || "No downstream calls";
        lane.value = r.alias || "";
      }
      if (key === "invariants") {
        lane.caption = sentence(r);
        lane.value = "per " + (r.window || "—");
      }
      rows.push(lane);
    }
  return {
    mode: s.mode,
    title: s.mode === "Invariants" ? "Invariants" : scenario?.name || "Scenarios",
    subtitle:
      s.mode === "Invariants"
        ? "Each rule applies to one route across all replicas."
        : scenario
          ? scenario.duration + " of traffic · Seed " + (scenario.seed || "0")
          : "Add a scenario to define traffic.",
    duration: scenario?.duration || "",
    lanes: rows,
  };
}

function transform(f, current) {
  const choices = [];
  const item = (id, label, note = "", bad = false) => ({ id: String(id), label, note, value: "", bad });
  let value = f.value ?? "",
    hint = f.placeholder || "";
  if (f.type === "list") {
    for (const [i, s] of current.entries()) choices.push(item(i, s.title, s.note));
  } else if (f.type === "object") {
    value = current ? "›" : "+";
    if (current) hint = "";
  } else if (f.options) {
    if (f.type !== "multi" && (f.optional || !value))
      choices.push(item("", hint ? "Default · " + hint : "Select…"));
    if (value && !f.options.includes(value)) choices.push(item(value, value + " · unresolved"));
    for (const v of f.options)
      choices.push(
        item(
          v,
          f.type === "switch" || f.key === "metric" ? pretty(v) : v,
          "",
          f.type === "multi" && current?.includes(v),
        ),
      );
  }
  return {
    key: f.key,
    label: f.label,
    kind: f.type,
    value,
    placeholder: hint,
    help: f.help || "",
    advanced: !!f.advanced,
    choices,
  };
}
function hint(r) {
  if (r.protocol) return r.protocol === "http1" ? "HTTP" : "Postgres";
  if (r.rps) return typeof r.rps === "string" ? n(r.rps) + " req/s" : "Variable";
  if (r.calls) return r.calls.length + " calls";
  if (r.count) return "×" + r.count;
  return "";
}

export async function build({
  query,
  render,
  run,
  library,
  contents,
  sectionName,
  selectedRoute,
  focus,
  tab,
  source,
  rule,
  exit,
  finish,
}) {
  const app = $("#app");
  const dialog = $("dialog");
  const key = run.id;
  const base = {
    name: run.name.split(" · ")[0],
    axes: Object.fromEntries(contents.graph.nodes.map((a) => [a.id, String(a.replicas)])),
    source: "",
    mode: "Scene",
    index: 0,
    path: [],
    tab: "scene",
    dirty: false,
  };
  let pressing = false,
    pendingVisual;
  let context = focus;
  const home = () => list().find((a) => a.name === context);
  const session = drafts.get(key);
  let s = session?.draft ?? {
    ...base,
    axes: { ...base.axes },
    docs: contents.docs,
    baseline_scene: contents.baseline_scene,
  };
  const longFields = new Map();
  let back = session?.back || [],
    forward = session?.forward || [],
    busy = false,
    info = "",
    advanced = false;
  const list = () => s.tree.scene.actors;
  const scenarios = () => s.tree.scenarios.scenarios;
  const sc = () => ["scenarios", "scenarios", s.index];
  const section = () => (s.mode === "Scene" ? [...actors] : s.mode === "Scenarios" ? sc() : [...rules]);
  const current = () => at(s.tree, s.path);
  const feedback = (message = "", error = false) => {
    info = message;
    const el = $("#feedback");
    el.textContent = message;
    el.dataset.error = String(error);
  };
  function guard(fn) {
    return async (e) => {
      if (busy) return;
      try {
        await fn(e);
      } catch (error) {
        feedback(error.message, true);
      }
    };
  }
  function updateButtons() {
    for (const op of ["undo", "redo"])
      app.querySelector('[data-op="' + op + '"]').disabled = !(op === "undo" ? back : forward).length;
    drafts.set(key, { draft: s, back, forward });
  }
  function savePoint() {
    back.push(structuredClone(s));
    if (back.length > 35) back.shift();
    forward = [];
  }
  function mutate(fn) {
    savePoint();
    try {
      fn();
    } catch (e) {
      s = back.pop();
      throw e;
    }
    s.dirty = true;
    feedback("Draft · original files unchanged");
    updateButtons();
  }
  async function asDocs(compact = false) {
    if (s.mode === "Source" || (!s.dirty && s.docs)) return s.docs;
    const output = await query("write", { tree: s.tree, compact });
    const docs = output.docs;
    for (const k of documents) if (s.original?.[k] === JSON.stringify(s.tree[k])) docs[k] = s.docs[k];
    return docs;
  }
  async function readDocs(s) {
    const data = await query("parse", { docs: s.docs });
    for (const [i, k] of documents.entries()) {
      const name = i === 0 ? "actors" : k;
      if (!Array.isArray(data.tree[k]?.[name])) throw Error("Add the " + name + " list to " + k + ".yaml.");
    }
    s.tree = data.tree;
    s.original = Object.fromEntries(documents.map((k) => [k, JSON.stringify(s.tree[k])]));
    s.index = Math.max(0, Math.min(s.tree.scenarios.scenarios.length - 1, s.index));
  }
  async function changeMode(mode) {
    if (mode === s.mode) return;
    if (mode === "Source") {
      s.docs = await asDocs();
      s.tab = s.mode.toLowerCase();
    } else if (s.mode === "Source") await readDocs(s);
    s.mode = mode;
    s.filter = "";
    s.group = "";
    s.skip = 0;
    s.path = section();
    if (mode === "Scene" && list().length)
      s.path.push(
        Math.max(
          0,
          list().findIndex((a) => a.name === context),
        ),
      );
    if (mode === "Invariants" && s.tree.invariants.invariants.length) {
      const ix = s.tree.invariants.invariants.findIndex((r) => r.target === selectedRoute);
      const first =
        ix < 0 && home()
          ? s.tree.invariants.invariants.findIndex((r) => r.target?.startsWith(context + "."))
          : ix;
      s.path.push(Math.max(0, first));
      s.skip = Math.floor(s.path.at(-1) / 40) * 40;
    }
    if (mode === "Scenarios" && scenarios()[s.index]?.events?.some((r) => r.target === context)) {
      const i = scenarios()[s.index].events.findIndex((r) => r.target === context);
      s.group = "events";
      s.skip = Math.floor(i / 40) * 40;
      s.path.push("events", i);
    }
    if (mode === "Scenarios" && !scenarios().length) s.path = ["scenarios"];
    display();
  }
  function display() {
    const grandstand = {
      "grandstand-tickets": "Grandstand · Tickets",
      "grandstand-streaming": "Grandstand · Streaming",
    };
    const examples = [
      ["", "From " + run.name],
      ["blank", "New empty model"],
      ...library.examples.map((k) => [k, grandstand[k] ?? pretty(k.replaceAll("-", " "))]),
      ["open", "Import model…"],
    ].map(([id, label]) => ({ id, label, note: "", value: "", bad: false }));
    app.innerHTML = render(13, { active: s.mode, source: s.source, examples });
    document.title = "RLab · " + s.name + " · " + s.mode;
    pendingVisual = null;
    app.querySelector("main").classList.toggle("source", s.mode === "Source");
    redraw(true);
    feedback(info);
    window.scrollTo(0, 0);
  }
  function sourceView() {
    const area = $("#board"),
      tools = $("#actions"),
      side = $("#properties");
    tools.replaceChildren();
    const pinned = s.baseline_scene !== undefined;
    const baseline = s.tab === "baseline_scene";
    for (const k of pinned ? [...documents, "baseline_scene"] : documents) {
      const b = button(k + ".yaml", "tab", k);
      if (k === s.tab) b.setAttribute("aria-current", "page");
      tools.append(b);
    }
    const input = node("textarea", "");
    input.id = "doc-" + s.tab;
    input.readOnly = baseline;
    input.value = baseline ? s.baseline_scene : s.docs[s.tab];
    input.spellcheck = false;
    input.setAttribute("aria-label", s.tab);
    area.replaceChildren(input);
    if (baseline) {
      side.replaceChildren(
        node("h2", "Baseline deployment"),
        node("p", "RLab fits responses against this fixed scene. Unpin to fit against scene.yaml instead."),
        button("Download baseline", "file"),
        button("Unpin baseline", "unpin"),
      );
      return;
    }
    const file = node("label", "Open file", "import"),
      pick = node("input", "");
    pick.id = "file";
    pick.type = "file";
    pick.accept = ".yaml,.yml,.json";
    file.append(pick);
    side.replaceChildren(
      node("h2", "Model source"),
      node(
        "p",
        "Edit a local copy. The visual editor keeps values and rewrites changed documents without comments or original formatting.",
      ),
      file,
      button("Download " + s.tab + ".yaml", "file"),
      node("p", "Export model saves all sources together. Use Import model to reopen that file."),
    );
    if (s.tab === "scene" && !pinned && /\blatency_ms\b/.test(s.docs.scene))
      side.append(
        node(
          "p",
          "Pin this deployment to fit measured responses against it while you edit the proposed deployment.",
        ),
        button("Pin as baseline", "pin"),
      );
  }
  function redraw(reset = false) {
    updateButtons();
    if (s.mode === "Source") return sourceView();
    visual();
    panel(reset);
    if (reset) snapToSelection();
  }
  function snapToSelection() {
    const target = $("#board .selected"),
      rows = $("#board .results-pane");
    if (target && rows) {
      const b = target.getBoundingClientRect(),
        r = rows.getBoundingClientRect();
      if (b.top < r.top || b.bottom > r.bottom) rows.scrollTop += b.top - r.top - r.height / 3;
    }
  }
  function fieldData() {
    if (!current() || Array.isArray(current())) return null;
    const d = describe(s.tree, s.path);
    longFields.clear();
    const controls = d.fields
      .filter((f) => !(s.path.length === 3 && s.path[0] === "scenarios" && f.type === "list"))
      .map((f) => {
        if (
          (f.type === "choice" && f.options.length > 80) ||
          (f.type === "list" && current()[f.key]?.length > 80)
        ) {
          longFields.set(f.key, f);
          return transform(
            {
              ...f,
              type: "object",
              options: null,
              placeholder: f.value || n(current()[f.key]?.length || 0) + " items",
            },
            false,
          );
        }
        let v = current()[f.key];
        if (f.type === "list")
          v = (v || []).map((obj, i) => {
            const action = obj.endpoint_name ?? obj.operation_name;
            const title = action && cityName(current().name)
              ? operationName(current().name + "." + action) : label(s.tree, [...s.path, f.key, i]);
            return { title, note: hint(obj) };
          });
        return transform(f, v);
      });
    const actor = s.path[1] === "actors" && s.path.length === 3;
    const span = current().replicas;
    if (actor && typeof span === "object") {
      controls.splice(
        1,
        0,
        transform({
          type: "int",
          label: "Replicas this run",
          key: "@replicas",
          value: s.axes[current().name] ?? span.min,
          help: "Choose " + span.min + "–" + span.max + " replicas for this simulation.",
        }),
      );
    }
    for (const c of controls) if (longFields.has(c.key)) c.value = "›";
    const parent = parentPath();
    const removable = typeof s.path.at(-1) === "number" || ["queue", "retry"].includes(s.path.at(-1));
    return {
      ...d,
      controls,
      advanced,
      removable,
      ordered: removable && typeof s.path.at(-1) === "number" && s.path.length > 3,
      parent: parent ? label(s.tree, parent) : "",
    };
  }
  function parentPath() {
    if (s.path.length <= 3) return null;
    return s.path.slice(0, typeof s.path.at(-1) === "number" ? -2 : -1);
  }
  function panel(reset = false) {
    const el = $("#properties");
    const y = el.scrollTop;
    const data = fieldData();
    if (data) {
      el.innerHTML = render(12, data);
      const rm = el.querySelector("[data-op=remove]");
      const kind = s.path.at(-2);
      if (rm) {
        const singular = {
          actors: current().type === "postgres" ? "database" : "service",
          invariants: "invariant",
          events: "event",
          workload: "traffic stream",
          journeys: "journey",
          calls: "call",
          routes: "route",
          operations: "operation",
          connections: "connection",
          histogram: "bin",
          points: "point",
          scenarios: "scenario",
        };
        rm.textContent = "Remove " + (singular[kind] || s.path.at(-1));
      }
    } else {
      const empty = s.mode === "Scene";
      el.replaceChildren(
        node("h2", empty ? "Start with a service" : "What must hold?"),
        node(
          "p",
          empty
            ? "A service receives requests through an HTTP route. Add a database and drag from the service port to connect it."
            : "Add a rule to check availability, latency, failures or attempts.",
        ),
      );
    }
    if (s.path[1] === "actors" && s.path.length === 3 && current()?.type === "service") {
      const b = button("Send traffic →", "traffic");
      b.className = "quick";
      el.append(b);
    }
    if (s.path.at(-2) === "connections") {
      const other = list().find((a) => a.name === current().target);
      if (other?.type === "postgres") {
        const source = list()[s.path[2]];
        const count = (a) =>
          typeof a.replicas === "object" ? s.axes[a.name] || a.replicas.min : a.replicas || "1";
        const total = list().reduce(
          (sum, a) =>
            sum +
            Number(count(a)) * Number(a.connections?.find((c) => c.target === other.name)?.pool?.size || 0),
          0,
        );
        const limit = Number(count(other)) * Number(other.max_connections);
        el.prepend(
          node(
            "p",
            source.name +
              " can open " +
              count(source) +
              " × " +
              current().pool?.size +
              " sessions. All configured pools allow " +
              n(total) +
              " of " +
              n(limit) +
              " available.",
            "budget" + (total > limit ? " over" : ""),
          ),
        );
      }
      el.append(button("Add call to journey →", "use"));
    }
    el.scrollTop = reset ? 0 : y;
  }
  function shelves() {
    const area = $("#board");
    const keepScroll = area.querySelector(".paper")?.parentElement?.scrollTop || 0;
    const data = lines(s);
    const keys = s.mode === "Invariants" ? ["invariants"] : ["workload", "journeys", "events"];
    const groups = { workload: "Traffic", journeys: "Journeys", events: "Events", invariants: "Invariants" };
    if (!keys.includes(s.group)) s.group = keys[0];
    const header = node("div", "", "shelves");
    for (const key of keys) {
      const b = button(
        groups[key] + "  " + n(data.lanes.filter((l) => l.action === key).length),
        "group",
        key,
      );
      if (s.group === key) b.setAttribute("aria-current", "page");
      header.append(b);
    }
    const input = node("input", "");
    input.type = "search";
    input.placeholder = "Filter " + groups[s.group].toLowerCase() + "…";
    input.value = s.filter || "";
    input.setAttribute("aria-label", input.placeholder.slice(0, -1));
    const counter = node("span", "");
    const results = node("div", "", "results-pane");
    const prev = button("←", "prev"),
      next = button("→", "next");
    prev.setAttribute("aria-label", "Previous results");
    next.setAttribute("aria-label", "Next results");
    const bulk = button("Edit matches", "bulk");
    bulk.hidden = s.group !== "invariants";
    header.append(input, counter, prev, next, bulk);
    area.replaceChildren(header, results);
    const limit = 40;
    const source = s.group === "invariants" ? s.tree.invariants.invariants : scenarios()[s.index]?.[s.group];
    const index = data.lanes
      .filter((l) => l.action === s.group)
      .map((l) => {
        const object = source[l.index];
        return [
          l,
          [l.name, l.value, l.caption, object.name, object.metric, object.entry, object.alias]
            .join(" ")
            .toLowerCase(),
        ];
      });
    const search = (follow = false) => {
      s.filter = input.value;
      const tokens = s.filter.toLowerCase().trim().split(/\s+/);
      const rows = index.filter(([, text]) => tokens.every((t) => text.includes(t))).map(([l]) => l);
      const start = Math.min(s.skip || 0, Math.floor(Math.max(0, rows.length - 1) / limit) * limit);
      s.skip = start;
      const page = rows.slice(start, start + limit);
      if (follow) {
        const next = page.find((r) => r.selected) || page[0];
        s.path =
          s.mode === "Invariants"
            ? next
              ? [...rules, next.index]
              : [...rules]
            : next
              ? [...sc(), s.group, next.index]
              : sc();
        for (const [row] of index) row.selected = next === row;
        panel(true);
      }
      bulk.textContent = "Edit " + n(rows.length) + (rows.length === 1 ? " match" : " matches");
      bulk.setAttribute("aria-label", "Edit matches");
      prev.disabled = start === 0;
      next.disabled = start + limit >= rows.length;
      bulk.disabled = !rows.length;
      counter.textContent = rows.length
        ? n(start + 1) + "–" + n(start + page.length) + " / " + n(rows.length)
        : "0 matches";
      results.innerHTML = render(14, { ...data, lanes: page });
      if (!page.length)
        results
          .querySelector(".paper")
          .append(
            node(
              "p",
              s.filter
                ? "No matches. Try a shorter search."
                : "Use the toolbar to add " + groups[s.group].toLowerCase() + ".",
              "empty",
            ),
          );
      results.scrollTop = 0;
      bulk.onclick = () => massEdit(rows);
    };
    input.oninput = () => {
      s.skip = 0;
      search(true);
    };
    input.onkeydown = (e) => {
      if (e.key === "Enter") results.querySelector("button")?.click();
    };
    prev.onclick = () => {
      s.skip -= limit;
      search(true);
    };
    next.onclick = () => {
      s.skip += limit;
      search(true);
    };
    search();
    results.scrollTop = keepScroll;
    if (s.mode === "Invariants") header.prepend(button("+ Invariant", "new", "invariants"));
    if (s.group === "workload" || s.group === "events") {
      for (const svg of area.querySelectorAll(".duration")) {
        svg.closest("button").title =
          "Click to inspect. Drag across the timeline to set the start and duration.";
      }
    }
  }
  function massEdit(rows) {
    const ruleset = s.tree.invariants.invariants;
    const field = node("select", ""),
      name = node("input", "");
    const keys = { window: "Observation window", min_samples: "Minimum samples" };
    const types = new Set(rows.map((r) => ruleset[r.index].metric));
    if (types.size === 1)
      Object.assign(
        keys,
        ruleset[rows[0].index].metric === "success_rate"
          ? { min: "Minimum success rate" }
          : { max: "Maximum" },
      );
    for (const [k, v] of Object.entries(keys)) field.add(new Option(v, k));
    field.setAttribute("aria-label", "Property");
    name.setAttribute("aria-label", "New value");
    const summary = node("p", ""),
      sample = node("div", "", "bulk-preview");
    const apply = node("button", "", "primary push"),
      cancel = node("button", "Cancel"),
      actions = node("div", "", "row");
    const preview = () => {
      const v = name.value.trim(),
        key = field.value;
      const changed = rows.filter((r) => ruleset[r.index][key] !== v);
      sample.replaceChildren();
      for (const l of changed.slice(0, 6)) {
        const r = ruleset[l.index];
        sample.append(node("code", r.name + "   " + (r[key] || "default") + " → " + (v || "…")));
      }
      if (changed.length > 6) sample.append(node("p", "and " + n(changed.length - 6) + " more"));
      summary.textContent =
        n(rows.length) + " matched · " + n(changed.length) + " would change. Undo restores them together.";
      apply.textContent = "Change " + n(changed.length) + " rules";
      apply.disabled = !v || !changed.length;
    };
    field.onchange = () => {
      name.value = "";
      name.placeholder = ruleset[rows[0].index][field.value] || "1";
      preview();
    };
    name.oninput = preview;
    apply.onclick = () => {
      const key = field.value,
        val = name.value.trim();
      const format =
        key === "min_samples"
          ? "count"
          : key === "window"
            ? "time"
            : key === "min"
              ? "percent"
              : ruleset[rows[0].index].metric === "latency"
                ? "time"
                : "count";
      if (
        (format === "count" &&
          (!/^(0|[1-9]\d{0,19})$/.test(val) ||
            BigInt(val) >= 2n ** 64n ||
            (key === "min_samples" && val === "0"))) ||
        (format === "time" && !ms(val)) ||
        (format === "percent" && (!/^\d+(\.\d{1,4})?%$/.test(val) || parseFloat(val) > 100))
      ) {
        summary.textContent =
          "Enter " +
          {
            count: key === "min_samples" ? "a positive whole number" : "a whole number",
            time: "a duration such as 100ms",
            percent: "a percentage such as 99.9%",
          }[format] +
          ".";
        return;
      }
      mutate(() => {
        for (const r of rows) change(s.tree, [...rules, r.index], key, val);
      });
      closeBox();
      redraw();
    };
    field.onchange();
    cancel.onclick = closeBox;
    dialog.className = "config";
    actions.append(cancel, apply);
    dialog.replaceChildren(node("h1", "Edit matching invariants"), summary, field, name, sample, actions);
    dialog.showModal();
    name.focus();
  }
  function indexPick(field, options, commit) {
    const search = node("input", "");
    search.type = "search";
    search.placeholder = "Filter " + field.toLowerCase() + "…";
    search.setAttribute("aria-label", "Filter options");
    const results = node("div", "", "picklist"),
      info = node("p", "");
    const dismiss = node("button", "Cancel");
    dismiss.onclick = closeBox;
    const batch = 60;
    let start = 0;
    const paint = () => {
      results.replaceChildren();
      const terms = search.value.toLowerCase().trim().split(/\s+/);
      const matches = options.filter(([, v]) => terms.every((t) => v.toLowerCase().includes(t)));
      info.textContent = n(matches.length) + " matches";
      for (const [k, v] of matches.slice(start, start + batch)) {
        const pick = node("button", v);
        pick.onclick = () => {
          closeBox();
          commit(k);
        };
        results.append(pick);
      }
      if (start > 0) {
        const prev = node("button", "← Previous");
        prev.onclick = () => {
          start -= batch;
          paint();
        };
        results.append(prev);
      }
      if (matches.length > start + batch) {
        const next = node("button", "Next →");
        next.onclick = () => {
          start += batch;
          paint();
        };
        results.append(next);
      }
      results.scrollTop = 0;
    };
    search.oninput = () => {
      start = 0;
      paint();
    };
    search.onkeydown = (e) => {
      if (e.key === "Enter") results.firstChild?.click();
      if (e.key === "ArrowDown") results.firstChild?.focus();
    };
    dialog.className = "config";
    dialog.replaceChildren(node("h1", field), search, info, results, dismiss);
    dialog.showModal();
    paint();
    search.focus();
  }

  // Input change fires between pointerdown and click. Replacing the target
  // during that interval loses a click on the map or the toolbar.
  function released() {
    pressing = false;
    const refresh = pendingVisual;
    if (refresh)
      setTimeout(() => {
        if (refresh === pendingVisual) refresh();
      }, 0);
  }
  function visual() {
    pendingVisual = null;
    const tools = $("#actions"),
      board = $("#board");
    tools.replaceChildren();
    if (s.mode === "Scene") {
      if (list().length) {
        const choice = node("select", "");
        choice.id = "actor";
        choice.setAttribute("aria-label", "Select actor");
        list().forEach((a, i) => choice.add(new Option(a.name, i, false, i === s.path[2])));
        if (list().length > 40) tools.append(button((list()[s.path[2]]?.name || "Actor") + "   ⌕", "locate"));
        else tools.append(choice);
        mountMap(
          board,
          list(),
          s.path[2] ?? -1,
          (view, scene) => render(view, mapDraft(scene, list(), scenarios()[s.index], at(s.tree, rules))),
          (i) => pick([...actors, i]),
          (from, to) => {
            if (busy) return;
            try {
              const path = [...actors, from, "connections"],
                target = list()[to].name;
              const i = list()[from].connections?.findIndex((c) => c.target === target) ?? -1;
              if (i !== -1) pick([...path, i]);
              else insert(path, target);
            } catch (e) {
              feedback(e.message, true);
            }
          },
        );
      } else board.replaceChildren(node("h1", "An empty scene"), node("p", "Add a service to begin."));
      tools.append(button("+ Service", "actor", "service"), button("+ Postgres", "actor", "postgres"));
    } else {
      if (s.mode === "Scenarios") {
        const choice = node("select", "");
        choice.id = "scenario";
        choice.setAttribute("aria-label", "Scenario");
        scenarios().forEach((a, i) => choice.add(new Option(a.name, i, false, i === s.index)));
        tools.append(choice, button("+ Scenario", "new", "scenarios"));
        if (scenarios().length)
          tools.append(
            button("+ Traffic", "new", "workload"),
            button("+ Journey", "new", "journeys"),
            button("+ Event", "new", "events"),
          );
      }
      shelves();
    }
  }
  function pick(path) {
    advanced = false;
    s.path = path;
    if (path[1] === "actors" && list()[path[2]]) context = list()[path[2]].name;
    const k = path[0] === "invariants" ? "invariants" : path[3];
    if (["invariants", "events", "workload", "journeys"].includes(k) && s.group !== k) {
      s.group = k;
      s.skip = 0;
      s.filter = "";
    }
    if (path[0] === "scenarios" && path.length > 2) s.index = path[2];
    redraw(true);
    if (window.innerWidth <= 760) $("#properties").scrollIntoView({ block: "start" });
  }
  function insert(path, variant) {
    let next;
    mutate(() => {
      next = add(s.tree, path, variant);
    });
    if (path[0] !== "scene") {
      s.group = path.at(-1);
      s.skip = Math.floor(next.at(-1) / 40) * 40;
      s.filter = "";
    }
    pick(next);
  }
  function cross(action) {
    const actor = list()[s.path[2]],
      edge = action === "use" ? current() : null;
    const route = actor.name + "." + actor.routes?.[0]?.endpoint_name;
    let next;
    mutate(() => {
      if (!scenarios().length) add(s.tree, ["scenarios", "scenarios"]);
      const scenario = scenarios()[s.index];
      if (edge) {
        let idx = scenario.journeys?.findIndex((j) => j.entry === route) ?? -1;
        if (idx === -1) {
          const p = add(s.tree, [...sc(), "journeys"]);
          idx = p.at(-1);
          at(s.tree, p).entry = route;
        }
        const dest = list().find((a) => a.name === edge.target);
        if (!dest) throw Error("Choose a destination first.");
        const targets = dest.routes ?? dest.operations ?? [];
        const candidate = targets
          .map((r) => dest.name + "." + (r.endpoint_name || r.operation_name))
          .find((q) => q !== route);
        if (!candidate) throw Error("Declare a different destination route.");
        next = add(s.tree, [...sc(), "journeys", idx, "calls"]);
        at(s.tree, next).target = candidate;
      } else {
        next = add(s.tree, [...sc(), "workload"]);
        at(s.tree, next).journey = route;
      }
      s.mode = "Scenarios";
      s.path = next;
      s.group = next[3];
      s.filter = "";
      s.skip = Math.floor(next[4] / 40) * 40;
    });
    display();
  }
  function remove() {
    const path = s.path,
      i = path.at(-1),
      parent = parentPath();
    const array = typeof i === "number";
    if (
      !confirm(
        "Remove " +
          label(s.tree, path) +
          "? References will stay visible for correction. You can undo this edit.",
      )
    )
      return;
    mutate(() => {
      const owner = at(s.tree, path.slice(0, -1));
      if (array) owner.splice(i, 1);
      else delete owner[i];
      if (array && !owner.length && ["connections", "journeys", "calls", "events"].includes(path.at(-2)))
        delete at(s.tree, path.slice(0, -2))[path.at(-2)];
      s.index = Math.max(0, Math.min(s.index, scenarios().length - 1));
    });
    const a = section();
    if (!parent && s.mode !== "Scenarios" && at(s.tree, a)?.length) a.push(0);
    pick(parent || a);
  }
  function move(step) {
    const i = s.path.at(-1),
      a = at(s.tree, s.path.slice(0, -1));
    if (!a[i + step]) return;
    mutate(() => {
      a.splice(i + step, 0, a.splice(i, 1)[0]);
      s.path[s.path.length - 1] += step;
    });
    redraw();
  }
  function history(op) {
    const prev = op === "undo" ? back : forward;
    if (!prev.length) return;
    (op === "undo" ? forward : back).push(s);
    s = prev.pop();
    info = "Draft · " + (op === "undo" ? "edit undone" : "edit restored");
    display();
  }
  function teardown() {
    app.onclick = app.onchange = app.oninput = app.onpointerdown = null;
    pendingVisual = null;
    window.removeEventListener("pointerup", released);
    window.removeEventListener("pointercancel", released);
    document.removeEventListener("keydown", keyDown);
    dialog.oncancel = dialog.onclick = null;
    app.inert = false;
  }
  function keyDown(e) {
    if (
      e.key.toLowerCase() === "z" &&
      (e.metaKey || e.ctrlKey) &&
      !dialog.open &&
      !busy &&
      !e.target.matches("input,textarea")
    ) {
      e.preventDefault();
      history(e.shiftKey ? "redo" : "undo");
    }
  }
  function closeBox() {
    dialog.close();
    dialog.replaceChildren();
    dialog.onclick = null;
    dialog.oncancel = null;
  }
  function status(msg, error = false) {
    const el = dialog.querySelector("p");
    el.textContent = msg;
    el.dataset.error = String(error);
  }
  async function prepare(validate) {
    const docs = await asDocs(true);
    const model = { docs, baseline_scene: s.baseline_scene };
    const { scenarios: names, axes, workload = {} } = await query("model", { ...model, describe: true });
    const scenario = node("select", "");
    scenario.setAttribute("aria-label", "Run scenario");
    names.forEach((v, i) => scenario.add(new Option(v, v, false, i === s.index)));
    const name = node("input", "");
    name.maxLength = 80;
    const axisInputs = axes.map((a) => {
      const f = node("input", "");
      f.type = "number";
      f.dataset.axis = a.name;
      f.min = a.min;
      f.max = a.max;
      f.value = s.axes[a.name] ?? a.min;
      f.setAttribute("aria-label", a.name + " replicas");
      return f;
    });
    const auto = () => {
      name.value = (
        s.name +
        " · " +
        (axisInputs.length
          ? axisInputs.map((a) => a.dataset.axis + " × " + a.value).join(", ")
          : scenario.value + " · " + (library.runs.length + 1))
      ).slice(0, 80);
    };
    auto();
    const traffic = () => workload[scenario.value] || {};
    const timeLabel = (t) => (t < 1000 ? n(t) + " ms" : n(t / 1000) + " s");
    const preview = node("div", "", "traffic-preview");
    preview.setAttribute("role", "status");
    const preferences = new Map();
    const detail = node("input", "");
    detail.type = "checkbox";
    detail.id = "individual";
    const params = () => ({
      ...model,
      details: detail.checked,
      name: name.value.trim(),
      scenario: scenario.value,
      replicas: axisInputs.map((el) => el.dataset.axis + "=" + el.value),
    });
    const axesBox = node("div", "", "runfields");
    const field = (title, input) => {
      const label = node("label", title);
      label.append(input);
      axesBox.append(label);
    };
    field("Recording name", name);
    field("Scenario", scenario);
    if (model.baseline_scene !== undefined)
      axesBox.append(
        node("div", "Calibration uses the pinned deployment in baseline_scene.yaml.", "recording-note"),
      );
    axisInputs.forEach((a) => {
      field(a.dataset.axis + " replicas (" + a.min + "–" + a.max + ")", a);
      a.oninput = auto;
    });
    const close = button("Back to model", "close"),
      go = button("Run simulation", "run"),
      cancel = button("Cancel run", "cancel");
    go.className = "primary push";
    cancel.className = "push";
    cancel.hidden = true;
    const tracing = node("label", " Record individual operations for tracing");
    tracing.prepend(detail);
    const recording = node("div", "", "recording-note");
    recording.id = "recording-note";
    detail.setAttribute("aria-describedby", recording.id);
    axesBox.append(tracing, recording);
    function showTraffic() {
      const { requests, streams, duration_ms, large, grouped } = traffic();
      preview.hidden = streams == null;
      const amount =
        requests == null
          ? "Variable request rate"
          : n(requests) + (requests === 1 ? " incoming request" : " incoming requests");
      const interval = duration_ms == null ? "" : " · " + timeLabel(duration_ms);
      preview.replaceChildren(
        node("b", amount),
        node("span", n(streams) + (streams === 1 ? " stream" : " streams") + interval),
      );
      detail.disabled = tracing.hidden = Boolean(grouped);
      detail.checked =
        !grouped && (preferences.get(scenario.value) ?? (!large && run.meta.mode === "detailed"));
      recording.hidden = detail.checked;
      recording.textContent = grouped
        ? "Grouped events retain one traceable example per failure group and exact frames."
        : "Group failures by route and millisecond. Trace the first request in each group.";
    }
    showTraffic();
    const progressBar = node("progress", "");
    progressBar.setAttribute("aria-label", "Virtual time elapsed");
    progressBar.hidden = true;
    const actions = node("div", "", "row");
    actions.append(close, cancel, go);
    dialog.className = "config";
    dialog.replaceChildren(
      node("h1", validate ? "Validate model" : "Run simulation"),
      preview,
      node("p", "Checking the configuration…"),
      progressBar,
      axesBox,
      actions,
    );
    let active,
      validation = 0,
      debounce;
    const check = async () => {
      const p = params(),
        version = ++validation;
      status("Checking the configuration…");
      try {
        const result = await query("model", { ...p, validate: true });
        const issues = Object.values(result.violations).map((v) => v.evidence);
        if (dialog.contains(axesBox) && version === validation && !active)
          status(
            issues.length
              ? "Configuration finding · " + issues.join("\n")
              : "No configuration violations. This run will create a separate local recording.",
            issues.length > 0,
          );
      } catch (e) {
        if (dialog.contains(axesBox) && version === validation && !active) status(e.message, true);
      }
    };
    axesBox.oninput = (e) => {
      if (e.target === name) return;
      if (e.target === detail) {
        preferences.set(scenario.value, detail.checked);
        recording.hidden = detail.checked;
        return;
      }
      if (e.target === scenario) {
        auto();
        showTraffic();
      }
      validation++;
      clearTimeout(debounce);
      debounce = setTimeout(() => {
        if (!active && dialog.contains(axesBox)) check();
      }, 250);
    };

    dialog.oncancel = (e) => {
      if (active) e.preventDefault();
    };
    dialog.onclick = async (e) => {
      const op = e.target.dataset.op;
      if (op === "close") return closeBox();
      if (op === "cancel" && active) {
        cancel.disabled = true;
        try {
          await query("cancel", { ticket: active });
        } catch (err) {
          status(err.message, true);
          cancel.disabled = false;
        }
      }
      if (op !== "run" || active) return;
      if (!name.value.trim()) return status("Name this recording.", true);
      validation++;
      clearTimeout(debounce);
      active = crypto.randomUUID();
      const ticket = active;
      const args = params();
      const duration = traffic().duration_ms;
      for (const el of [close, go, ...axesBox.querySelectorAll("input,select")]) el.disabled = true;
      cancel.hidden = false;
      cancel.disabled = false;
      go.hidden = true;
      status("Simulating locally…");
      if (duration) {
        progressBar.max = duration;
        progressBar.value = 0;
        progressBar.hidden = false;
      }
      let requested = false;
      const meter = setInterval(async () => {
        if (requested) return;
        requested = true;
        try {
          const progress = await query(cancel.disabled ? "cancel" : "progress", { ticket });
          if (active !== ticket || !progress.running) return;
          if (progress.cancelling) return status("Cancelling…");
          const elapsed = progress.tick;
          if (!duration) return status("Simulating · " + timeLabel(elapsed) + " of virtual time");
          progressBar.value = Math.min(elapsed, duration);
          if (elapsed >= duration) return status("Traffic complete · Finishing outstanding requests…");
          const percent = Math.floor((100 * elapsed) / duration);
          status(percent + "% · " + timeLabel(elapsed) + " of " + timeLabel(duration) + " virtual time");
        } catch (error) {
          if (active === ticket) status(error.message, true);
        } finally {
          requested = false;
        }
      }, 200);
      try {
        const result = await query("model", { ...args, ticket });
        active = null;
        if (s.mode === "Source") s.index = names.indexOf(args.scenario);
        axisInputs.forEach((f) => (s.axes[f.dataset.axis] = f.value));
        closeBox();
        teardown();
        await finish(result.id);
      } catch (error) {
        active = null;
        status(error.message, true);
        cancel.hidden = true;
        go.hidden = false;
        progressBar.hidden = true;
        for (const el of [close, go, ...axesBox.querySelectorAll("input,select")]) el.disabled = false;
        showTraffic();
      } finally {
        clearInterval(meter);
      }
    };
    dialog.showModal();
    check();
  }
  async function load(source, file) {
    const next = {
      ...base,
      axes: {},
      source,
      name: source ? pretty(source.replaceAll("-", " ")) : base.name,
      dirty: true,
    };
    if (source === "blank") {
      next.name = "Untitled";
      next.tree = blank();
    } else {
      if (file) {
        if (file.size > 32 * 1024 ** 2) throw Error("Choose a model below 32 MiB.");
        const pack = JSON.parse(await file.text());
        if (pack.format !== "rlab-studio-1" || !documents.every((k) => typeof pack.docs?.[k] === "string"))
          throw Error("Choose a Studio model export.");
        next.name = String(pack.name).slice(0, 60);
        next.docs = pack.docs;
        if ("baseline_scene" in pack) {
          if (typeof pack.baseline_scene !== "string" || new Blob([pack.baseline_scene]).size > 4 * 1024 ** 2)
            throw Error("The baseline scene must be YAML or JSON text up to 4 MiB.");
          next.baseline_scene = pack.baseline_scene;
        }
        next.axes = Object.fromEntries(
          Object.entries(pack.axes || {}).filter(([, v]) => typeof v === "string" && /^\d+$/.test(v)),
        );
        next.source = "open";
      } else next.docs = source ? await query("example", { name: source }) : contents.docs;
      await readDocs(next);
      if (!source) {
        next.axes = { ...base.axes };
        next.baseline_scene = contents.baseline_scene;
        next.dirty = false;
        next.index = Math.max(
          0,
          next.tree.scenarios.scenarios.findIndex((c) => c.name === run.meta.scenario),
        );
      }
    }
    savePoint();
    s = next;
    s.path = s.tree.scene.actors.length
      ? [
          ...actors,
          Math.max(
            0,
            list().findIndex((a) => a.name === focus),
          ),
        ]
      : [...actors];
    info = "Local draft · Undo restores the previous model";
    display();
  }
  async function lock(task) {
    busy = true;
    app.inert = true;
    try {
      await task();
    } finally {
      busy = false;
      app.inert = false;
    }
  }
  app.onclick = guard(async (e) => {
    const b = e.target.closest("[data-op]");
    if (!b) return;
    const { op, k, n } = b.dataset;
    switch (op) {
      case "exit":
        teardown();
        return exit();
      case "undo":
      case "redo":
        return history(op);
      case "locate":
        return indexPick(
          "Find actor",
          list().map((a, i) => [i, a.name]),
          (i) => pick([...actors, i]),
        );
      case "group": {
        if (s.group === k) return;
        s.group = k;
        s.filter = "";
        s.skip = 0;
        const records = scenarios()[s.index]?.[k] || [];
        const i = records.findIndex((r) =>
          [r.target, r.entry, r.journey, ...(r.calls || []).map((c) => c.target)].some(
            (v) => v === context || v?.startsWith(context + "."),
          ),
        );
        if (i >= 0) s.skip = Math.floor(i / 40) * 40;
        return pick(records.length ? [...sc(), k, Math.max(0, i)] : sc());
      }
      case "mode":
        return lock(() => changeMode(k));
      case "tab":
        s.tab = k;
        return sourceView();
      case "pin":
      case "unpin":
        mutate(() => {
          s.baseline_scene = op === "pin" ? s.docs.scene : undefined;
          s.tab = op === "pin" ? "baseline_scene" : "scene";
        });
        return sourceView();
      case "actor":
        return insert(actors, k);
      case "map-route":
        return pick([...actors, s.path[2], k, Number(n)]);
      case "parent":
        return pick(parentPath());
      case "open": {
        const path = [...s.path, k];
        if (longFields.has(k)) {
          const field = longFields.get(k);
          if (field.type === "list")
            return indexPick(
              field.label,
              current()
                [k].map((r, i) => [i, label(s.tree, [...path, i])])
                .concat([[-1, "+ Add"]]),
              (i) => (i === -1 ? insert(path) : pick([...path, i])),
            );
          return indexPick(
            field.label,
            field.options.map((v) => [v, v]),
            guard((v) => {
              mutate(() => change(s.tree, s.path, k, v));
              redraw();
            }),
          );
        }
        if (n != null) return pick([...path, +n]);
        return at(s.tree, path) ? pick(path) : insert(path);
      }
      case "pick":
        return pick(k === "invariants" ? [...rules, +n] : [...sc(), k, +n]);
      case "new":
        if (!scenarios().length && !["invariants", "scenarios"].includes(k))
          throw Error("Add a scenario first.");
        return insert(
          k === "invariants" ? rules : k === "scenarios" ? ["scenarios", "scenarios"] : [...sc(), k],
        );
      case "add":
        return insert([...s.path, k]);
      case "traffic":
      case "use":
        return cross(op);
      case "remove":
        return remove();
      case "up":
      case "down":
        return move(op === "up" ? -1 : 1);
      case "validate":
      case "prepare":
        return lock(() => prepare(op === "validate"));
      case "save":
        return lock(async () =>
          download(
            "experiment.rlab.json",
            JSON.stringify(
              {
                format: "rlab-studio-1",
                name: s.name,
                docs: await asDocs(),
                axes: s.axes,
                baseline_scene: s.baseline_scene,
              },
              null,
              2,
            ),
          ),
        );
      case "file":
        return download(s.tab + ".yaml", s.tab === "baseline_scene" ? s.baseline_scene : s.docs[s.tab]);
    }
  });
  app.oninput = (e) => {
    if (e.target.matches("textarea")) {
      if (!e.target.dataset.changed) {
        savePoint();
        e.target.dataset.changed = "true";
        updateButtons();
      }
      s.docs = { ...s.docs, [s.tab]: e.target.value };
      s.dirty = true;
      feedback("Edited source · select a visual view to parse it");
    }
  };
  app.onchange = guard(async (e) => {
    const f = e.target;
    const k = f.dataset.field;
    if (f.id === "scenario") return pick(["scenarios", "scenarios", +f.value]);
    if (f.id === "actor") return pick([...actors, +f.value]);
    if (f.id === "file") {
      const file = f.files[0];
      if (!file) return;
      if (file.size > 4 * 1024 ** 2) throw Error("Each document can be up to 4 MiB.");
      await lock(async () => {
        const text = await file.text();
        mutate(() => {
          s.docs = { ...s.docs, [s.tab]: text };
        });
        sourceView();
      });
      return;
    }
    if (f.id === "examples") {
      const name = f.value;
      f.value = s.source;
      if (name === "open") {
        const input = node("input", "");
        input.type = "file";
        input.accept = ".json";
        input.onchange = guard(() => lock(() => load(name, input.files[0])));
        input.click();
        return;
      }
      return lock(() => load(name));
    }
    if (!k) return;
    const path = s.path;
    const val =
      f.type === "checkbox"
        ? [...$("#properties").querySelectorAll("[data-field=after]:checked")].map((el) => el.value)
        : f.value.trim();
    advanced = !!$("#properties details")?.open;
    try {
      mutate(() => {
        const x = current(),
          old = x.name;
        if (k === "@replicas") {
          if (!/^\d+$/.test(val)) throw Error("Enter a replica count.");
          s.axes[x.name] = val;
        } else {
          change(s.tree, path, k, val);
          if (k === "name" && path[1] === "actors" && Object.hasOwn(s.axes, old)) {
            s.axes[val] = s.axes[old];
            delete s.axes[old];
          }
        }
      });
    } catch (e) {
      panel();
      throw e;
    }
    if (pressing) pendingVisual = visual;
    else visual();
    // Keep the focus chain and pending pointer-up intact during text edits.
    if (f.tagName === "SELECT" || k === "idle_timeout_ms") panel();
    else $("#properties h2").textContent = displayText(label(s.tree, path));
  });
  app.onpointerdown = (e) => {
    pressing = true;
    const svg = e.target.closest("svg.duration");
    if (!svg || busy || e.button !== 0) return;
    const rect = svg.getBoundingClientRect(),
      item = svg.closest("button").dataset;
    const total = ms(scenarios()[s.index].duration);
    if (!total || total > 86400000) return;
    const snap = Math.max(1, Math.round(total / 200));
    const tick = (x) =>
      Math.min(total, Math.max(0, Math.round((((x - rect.left) / rect.width) * total) / snap) * snap));
    const origin = tick(e.clientX);
    function range(x) {
      const start = Math.min(tick(x), origin, total - 1);
      return [start, Math.max(1, Math.abs(tick(x) - origin))];
    }
    svg.setPointerCapture(e.pointerId);
    svg.onpointermove = (event) => {
      if (Math.abs(event.clientX - e.clientX) < 4) return;
      const [start, w] = range(event.clientX);
      svg.firstChild.setAttribute("x", (1000 * start) / total);
      svg.firstChild.setAttribute("width", (1000 * w) / total);
      feedback(n(start) + " – " + n(start + w) + " ms");
    };
    svg.onpointercancel = () => visual();
    svg.onpointerup = (event) => {
      if (Math.abs(event.clientX - e.clientX) < 4) return;
      const [start, w] = range(event.clientX);
      const p = [...sc(), item.k, +item.n];
      mutate(() => {
        const row = at(s.tree, p);
        row[item.k === "events" ? "at" : "start"] = start + "ms";
        row.duration = w + "ms";
      });
      pick(p);
    };
  };
  document.addEventListener("keydown", keyDown);
  window.addEventListener("pointerup", released);
  window.addEventListener("pointercancel", released);
  if (!s.tree) {
    try {
      if (contents.raw) {
        s.tree = structuredClone(contents.raw);
        s.original = Object.fromEntries(documents.map((k) => [k, JSON.stringify(s.tree[k])]));
      } else await readDocs(s);
      s.index = Math.max(
        0,
        scenarios().findIndex((c) => c.name === run.meta.scenario),
      );
    } catch (error) {
      s.mode = "Source";
      info = error.message;
    }
  }
  if (s.source) info = "Resumed " + s.name + " · Select From " + run.name + " to restore the recording.";
  if (source && s.mode !== "Source") {
    try {
      s.docs = await asDocs();
      s.tab = tab;
      s.mode = "Source";
    } catch (error) {
      info = error.message;
    }
  } else if (source) s.tab = tab;
  else if (s.mode !== "Source" && focus && list().some((a) => a.name === focus)) {
    s.mode = "Scene";
    s.path = [...actors, list().findIndex((a) => a.name === focus)];
  }
  if (s.mode !== "Source" && rule) {
    const found = s.tree.invariants.invariants.findIndex((r) => "user." + r.name + " " + r.target === rule);
    if (found >= 0) {
      s.mode = "Invariants";
      s.path = [...rules, found];
      s.group = "invariants";
      s.filter = "";
      s.skip = Math.floor(found / 40) * 40;
    }
  }
  if (!s.path.length && s.mode !== "Source") s.path = section();
  if (sectionName && s.mode !== "Source" && sectionName !== s.mode) return changeMode(sectionName);
  display();
}
