// Browser boundary. Blood produces the DOM fragments. Only the local bridge
// has file access. Query epochs keep a late reply from replacing a newer view.
import { displayMarkup, displayText, matches, operationName } from "./display.js";
const $ = (selector) => document.querySelector(selector);
const dialog = $("dialog");
const input = new TextEncoder(),
  output = new TextDecoder("utf-8", { fatal: true });
const pages = ["Investigate", "Scene", "Scenarios", "Failures", "Telemetry", "Capabilities", "Compare"];

const row = (id, label, note = "", value = "", bad = false) => ({
  id: String(id),
  label,
  note,
  value: String(value),
  bad,
});
const group = (title, action, rows) => ({ title, action, rows });
const num = (n) => (n == null ? "—" : n.toLocaleString("en-US"));
const serviceOf = (route) => route.split(".")[0];
const countLabel = (value, singular, plural = singular + "s") =>
  num(value) + " " + (value === 1 ? singular : plural);
let frameError,
  pendingFrame,
  lastFrame,
  entryRoute,
  streamFilter = "";
const seriesCache = new Map();
function readSeries(params) {
  const key = JSON.stringify([run.id, params]);
  if (!seriesCache.has(key)) {
    if (seriesCache.size >= 24) seriesCache.delete(seriesCache.keys().next().value);
    const job = query("series", params);
    seriesCache.set(key, job);
    job.catch(() => {
      if (seriesCache.get(key) === job) seriesCache.delete(key);
    });
  }
  return seriesCache.get(key);
}
let wasm, library, run, contents, focus, journey, tick, before;
let current = "Investigate",
  epoch = 0,
  seekEpoch = 0,
  full = false,
  windowMs,
  plot,
  pin;
let filter = "",
  capability = "connection-pool",
  offset = 0,
  target = "",
  metric = "simulation.failed_requests";
const frames = new Map();
const graph = () => contents.graph;
const report = () => contents.report;
const node = () => graph().nodes.find((n) => n.id === focus);
const atEnd = (t) => Math.max(0, Math.min(run.meta.end_ms - 1, Math.round(t)));
const options = (values, selected, title) => {
  const select = document.createElement("select");
  select.setAttribute("aria-label", title);
  for (const [value, label] of values) select.add(new Option(displayText(label), value, false, value === selected));
  return select;
};

function render(view, model) {
  const bytes = input.encode(JSON.stringify(model));
  const src = wasm.blood_alloc(bytes.length, 16);
  if (!src) throw Error("Insufficient WebAssembly memory.");
  try {
    new Uint8Array(wasm.memory.buffer, src, bytes.length).set(bytes);
    for (let size = 65536; size <= 16 * 1024 * 1024;) {
      const out = wasm.blood_alloc(size, 16);
      if (!out) break;
      const allocated = size;
      try {
        const n = wasm.render(view, src, bytes.length, out, size);
        if (!n) throw Error(`The recording does not match view ${view}. Check the engine version.`);
        if (n <= size) return displayMarkup(output.decode(new Uint8Array(wasm.memory.buffer, out, n)));
        size = n;
      } finally {
        wasm.blood_free(out, allocated);
      }
    }
    throw Error("This view is too large to display.");
  } finally {
    wasm.blood_free(src, bytes.length);
  }
}

async function query(action, data = {}) {
  const response = await fetch("/query", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ id: run?.id, action, ...data }),
  });
  const result = await response.json();
  if (!response.ok) throw Error(result.error || "The local connection was refused.");
  return result;
}

function fail(error) {
  const box = $("#feedback");
  if (box) {
    box.dataset.error = "true";
    box.textContent = error.message;
    return;
  }
  $("#error").hidden = false;
  $("#error").textContent = error.message + "   ×";
  if ($("#status")) $("#status").textContent = "";
}
window.addEventListener("unhandledrejection", (e) => fail(e.reason));
window.addEventListener("error", (e) => fail(e.error || Error(e.message)));
$("#error").onclick = () => ($("#error").hidden = true);

async function openRun(id, retain = false) {
  leaveNetwork();
  pause();
  const token = ++epoch;
  const data = await query("open", { id });
  if (token !== epoch) return;
  const last = run;
  contents = data;
  run = library.runs[id];
  before =
    last && last.id !== id && last.meta.scenario === run.meta.scenario
      ? last.id
      : (
          library.runs.find((r) => r.id !== id && r.meta.scenario === run.meta.scenario) ??
          library.runs.find((r) => r.id !== id)
        )?.id;
  const first = data.first[0];
  const timed = Object.entries(report().violations)
    .filter(([, v]) => v.first_ms != null)
    .sort((a, b) => a[1].first_ms - b[1].first_ms)[0];
  const subject = timed?.[0].split(" ").at(-1).replace(/-\d+$/, "");
  const entry = graph().workload.find((w) => report().routes[w.route]?.failures) ?? graph().workload[0];
  const defaultNode = serviceOf(first?.target || subject || entry?.route || graph().nodes[0].id);
  if (!retain || last?.meta.scenario !== run.meta.scenario || !node())
    focus = graph().nodes.find((n) => n.id === defaultNode)?.id || graph().nodes[0].id;
  tick = atEnd(
    retain && last?.meta.scenario === run.meta.scenario ? tick : (first?.tick_ms ?? timed?.[1].first_ms ?? 0),
  );
  streamFilter = "";
  journey = entryRoute = entry?.route || graph().nodes[0].routes[0];
  windowMs = null;
  full = run.meta.mode === "metrics" || run.meta.bucket_ms >= 1000;
  frames.clear();
  pin = null;
  lastFrame = null;
  frameError = null;
  finding = null;
  rootId = run.meta.mode === "detailed" ? first?.root : null;
  selectedRoute =
    retain && node().routes.includes(selectedRoute)
      ? selectedRoute
      : node().routes.includes(first?.target)
        ? first.target
        : node().routes[0];
  if (first?.target !== selectedRoute) rootId = null;
  lens = rootId != null && !retain && first?.kind !== "connection_limit" ? "Trace" : "Capacity";
  if (graph().nodes.length < 64 || (retain && last?.meta.scenario === run.meta.scenario)) {
    const { selectionFor } = await import("./system.js");
    if (token !== epoch) return;
    selectionFor(run.meta.scenario).run.at = tick;
  }
  await navigate("Investigate");
}

function recordingName(r) {
  if (window.innerWidth >= 590) return r.name;
  if (["Grandstand-Streaming", "Grandstand-Tickets"].includes(r.meta.scenario))
    return r.name.replace("Slow rights checks", "Slow").replace("Slow seat writes", "Slow");
  return r.id + 1 + " · " + r.name.split(" · ").at(-1);
}

function shell() {
  $("#app").innerHTML = render(4, {
    title: String(run.id),
    scenario: run.meta.scenario,
    current,
    pages: library.system ? pages : pages.slice(1),
    checks: Object.keys(report().violations).length,
    runs: library.runs.map((r) => row(r.id, recordingName(r))),
    service: focus,
    services: graph().nodes.map((n) => row(n.id, n.id)),
    tick,
    end: run.meta.end_ms,
    grouped: run.meta.mode === "replay",
  });
  document.title = `RLab · ${run.name} · ${current}`;
}

function bar() {
  const div = document.createElement("div");
  div.className = "toolbar";
  $("#page").append(div);
  return div;
}
function button(label, action, value = "") {
  const el = document.createElement("button");
  el.textContent = displayText(label);
  el.dataset.do = action;
  el.dataset.value = value;
  return el;
}
function pane(html) {
  const part = document.createElement("div");
  part.innerHTML = html;
  $("#page").append(part);
}
let playback;
function pause() {
  clearTimeout(playback);
  playback = undefined;
  const control = $("#play");
  document.body.classList.remove("playing");
  if (control) {
    control.textContent = "▶";
    control.setAttribute("aria-label", "Play replay");
  }
}

function play() {
  if (playback != null) return pause();
  const control = $("#play");
  if (!control || !plot || control.disabled) return;
  document.body.classList.add("playing");
  control.textContent = "Ⅱ";
  control.setAttribute("aria-label", "Pause replay");
  const advance = async () => {
    const next = tick >= plot.end - 1 ? plot.start : Math.min(tick + plot.step, plot.end - 1);
    const stamp = performance.now();
    const id = playback;
    await seek(next);
    if (id !== playback) return;
    if (!plot || tick >= plot.end - 1 || document.hidden) return pause();
    playback = setTimeout(advance, Math.max(0, 100 - (performance.now() - stamp)));
  };
  playback = setTimeout(advance, 0);
}

let releaseNetwork, workspace;
const inspecting = () => current === "Investigate" && $(".lab") && !$(".lab").hidden;
function dismissInspector() {
  if (!inspecting()) return;
  pause();
  seekEpoch++;
  detailEpoch++;
  epoch++;
  $(".lab").hidden = true;
  $(".lab").classList.remove("opened");
  $("#main").classList.remove("inspecting");
  indexPanel = undefined;
  lastFrame = null;
  plot = null;
}
function inspectInterval() {
  const selected = workspace?.interval();
  if (!selected) return;
  const { service, start, width } = selected,
    first = contents.first[0];
  if (
    first &&
    first.tick_ms >= start &&
    first.tick_ms < start + width &&
    (!service || serviceOf(first.target) === service)
  )
    return selectObject(
      { route: first.target, time: first.tick_ms, root: first.root, kind: first.kind },
      "Capacity",
    );
  return selectObject(
    {
      service: service || focus,
      route: !service || service === focus ? selectedRoute : undefined,
      time: tick >= start && tick < start + width ? tick : start,
    },
    "Capacity",
  );
}
async function inspectHere() {
  if (current !== "Investigate") {
    const next = run.id;
    const { selectionFor } = await import("./system.js");
    if (run.id !== next) return;
    const state = selectionFor(run.meta.scenario);
    state.observed = false;
    state.run.at = tick;
    // Keep the frame responsive while the graph reads a large recording.
    const mount = navigate("Investigate");
    mount.catch(fail);
  }
  workspace?.pause();
  pause();
  const token = ++epoch;
  seekEpoch++;
  plot = null;
  lastFrame = null;
  const lab = $(".lab");
  if (!lab) return;
  lab.hidden = false;
  lab.classList.remove("opened");
  $("#main").classList.add("inspecting");
  for (const name of ["#picture", "#trace", "#detail", "#probe", "#catalog"]) $(name).replaceChildren();
  hub();
  if (innerWidth <= 900) lab.scrollIntoView({ block: "start" });
  return replay(token);
}
function leaveNetwork() {
  releaseNetwork?.();
  releaseNetwork = undefined;
  workspace = undefined;
}
async function navigate(name) {
  leaveNetwork();
  pause();
  const token = ++epoch;
  lastFrame = null;
  seekEpoch++;
  plot = null;
  filter = "";
  $("#error").hidden = true;
  current = name;
  shell();
  window.scrollTo(0, 0);
  if (name === "Investigate") {
    const page = $("#page");
    const { system } = await import("./network.js");
    if (!page.isConnected) return;
    return system({
      page,
      render,
      query,
      row,
      num,
      dialog,
      run,
      contents,
      study: library.sample === run.meta.scenario,
      active: () => page.isConnected,
      inspect: inspectInterval,
      timing: showTiming,
      dismiss: dismissInspector,
      register: (release, controls) => {
        releaseNetwork = release;
        workspace = controls;
      },
      back: () => navigate(name),
      replay: (service, time, route, root) => selectObject({ service, time, route, root }, "Capacity"),
      telemetry: (route) => {
        aim({ route });
        metric = "route.rps";
        return navigate("Telemetry");
      },
    });
  }
  if (name === "Scene" || name === "Capabilities") return browse();
  if (name === "Scenarios") return scenarios();
  if (name === "Telemetry") return telemetry(token);
  if (name === "Failures") return failures(token);
  if (name === "Compare") return compare(token);
}

let lens = "Capacity",
  rootId,
  selectedRoute,
  finding,
  indexPanel,
  detailEpoch = 0;
const traces = new Map();
const modes = () => document.querySelectorAll("[data-do=lens]");
function evidenceHeader() {
  const n = node(),
    r = report().routes[selectedRoute];
  const kind = contents.first[0];
  const code = finding ? report().violations[finding] : null;
  const event = kind && kind.target === selectedRoute ? kind : null;
  let origin = n.kind === "database" ? "PostgreSQL" : "Service";
  const count = r
    ? num(r.failures) + " of " + num(r.attempts) + (r.attempts === 1 ? " attempt failed" : " attempts failed")
    : "";
  if (n.replicas) origin += " · " + num(n.replicas) + (n.replicas === 1 ? " replica" : " replicas");
  let title = selectedRoute || focus;
  const message = event
    ? "First " + prettyEvent(event.kind).toLowerCase() + " at " + num(event.tick_ms) + " ms"
    : "";
  const active = contents.raw?.scenarios?.scenarios?.find((s) => s.name === run.meta.scenario);
  const effect = active?.events?.find((e) => e.target === focus);
  const bits = effect && Object.entries(effect).find(([k]) => !["target", "at", "duration"].includes(k));
  const time = (s) => parseInt(s) * (s.endsWith("ms") ? 1 : s.endsWith("s") ? 1000 : 60000);
  const settings = bits
    ? "Injected " +
      (bits[0] === "extra_ms" ? "+" + bits[1] + " ms" : bits[1] + " " + bits[0].replaceAll("_", " ")) +
      " · " +
      num(time(effect.at)) +
      "–" +
      num(time(effect.at) + time(effect.duration)) +
      " ms"
    : "";
  $("#headline").innerHTML = render(2, { title, origin, event: message, count, settings });
  if (title.includes(".") && title === displayText(title)) {
    const index = title.indexOf(".") + 1;
    $("#headline h1").replaceChildren(
      title.slice(0, index),
      document.createElement("wbr"),
      title.slice(index),
    );
  }
  if (report().requests >= 1_000_000) {
    const exposure = button(
      num(report().requests) + " requests · " + num(report().failed_requests) + " failed",
      "page",
      "Failures",
    );
    exposure.className = "phone-volume";
    $("#headline").prepend(exposure);
  }
  if (code?.first_ms === null) $("#headline .eyebrow").textContent = "Configuration · No event time";
  $("#edit-here").textContent = finding?.startsWith("user.") ? "Edit rule" : "Edit model";
  $("#edit-here").title = "Edit a copy of " + displayText(finding || focus);
}
function prettyEvent(kind) {
  return (
    {
      connection_limit: "Connection refused",
      pool_full: "Pool full",
      downstream: "Downstream failure",
      timeout: "Timeout",
    }[kind] || kind.replaceAll("_", " ")
  );
}
const recentLosses = new Map();

function showCapacity(frame) {
  const box = $("#picture");
  if (graph().nodes.length < 64) {
    box.innerHTML = render(1, frame);
    return;
  }
  const routes = node()
    .routes.map((name) => {
      const { completed, failures, p99_ms } = report().routes[name];
      return { name, label: operationName(name), completed, failures, p99: p99_ms };
    })
    .sort((a, b) => b.failures - a.failures || b.completed - a.completed);
  const same = box.dataset.actor === frame.name && box.dataset.run === String(run.id);
  box.dataset.run = String(run.id);
  const scrolls = [".pr-side", ".pr-list"].map((selector) => ({
    selector,
    top: same ? box.querySelector(selector)?.scrollTop : 0,
  }));
  box.dataset.actor = frame.name;
  box.innerHTML = render(26, { frame, routes });
  for (const { selector, top } of scrolls) if (top) box.querySelector(selector).scrollTop = top;
  if (report().routes[selectedRoute]?.failures) {
    const route = selectedRoute;
    const slot = $("#pressure-events");
    const key = run.id + "/" + route;
    if (!recentLosses.has(key)) {
      if (recentLosses.size >= 12) recentLosses.delete(recentLosses.keys().next().value);
      const job = query("events", { target: route });
      recentLosses.set(key, job);
      job.catch(() => recentLosses.delete(key));
    }
    recentLosses
      .get(key)
      .then((page) => {
        if (!slot.isConnected) return;
        slot.innerHTML = render(27, {
          route,
          tick: frame.tick,
          events: page.events.slice(0, 16),
          more: page.next_offset != null || page.events.length > 16,
        });
        if (scrolls[0].top) box.querySelector(".pr-side").scrollTop = scrolls[0].top;
      })
      .catch((error) => {
        if (slot.isConnected) slot.textContent = error.message;
      });
  }
  for (const row of box.querySelectorAll("[data-do=operation]"))
    if (row.dataset.value === selectedRoute) row.setAttribute("aria-current", "true");
}

function setLens(mode) {
  if (mode === "Trace" && (run.meta.mode !== "detailed" || rootId == null)) mode = "Capacity";
  lens = mode;
  const token = ++detailEpoch;
  if (!$("#lens")) return;
  for (const el of modes()) {
    if (el.dataset.value === "Trace") {
      el.textContent = rootId != null ? "Trace #" + rootId : "Trace";
      el.setAttribute("aria-label", "Trace");
      el.removeAttribute("title");
    }
    el.disabled = el.dataset.value === "Trace" && (run.meta.mode !== "detailed" || rootId == null);
    if (el.disabled)
      el.title =
        run.meta.mode === "detailed"
          ? "Select an event from a request first."
          : "Run with individual operations recorded to inspect a request.";
    el.setAttribute("aria-pressed", String(mode === el.dataset.value));
  }
  $("#picture").hidden = mode !== "Capacity";
  if (mode === "Capacity" && lastFrame) showCapacity(lastFrame);
  $("#detail").hidden = mode === "Capacity";
  $("#detail").replaceChildren();
  $("#detail").scrollTop = 0;
  if (mode === "Dependencies") {
    const root = $("#detail");
    import("./impact.js")
      .then(({ impact }) => {
        if (token !== detailEpoch || !root.isConnected) return;
        impact({
          root,
          render,
          contents,
          route: selectedRoute || node().routes[0],
          select: (route) => selectObject({ route, service: serviceOf(route) }, "Dependencies"),
        });
      })
      .catch(fail);
  }
  if (mode === "Trace") {
    $("#detail").textContent = "Reading recorded operations…";
    const k = [run.id, rootId].join("/");
    const ready = traces.has(k) ? Promise.resolve(traces.get(k)) : query("trace", { root: rootId });
    ready
      .then((data) => {
        if (token !== detailEpoch || !$("#detail")) return;
        if (traces.size >= 10) traces.delete(traces.keys().next().value);
        traces.set(k, data);
        displayTrace(data);
      })
      .catch(fail);
  }
  updateFollow();
  $("#map-request").onclick = () => {
    const snapshot = { tick_ms: tick, target: selectedRoute, root: rootId };
    workspace?.locateEvent(snapshot);
  };
  if (mode === "Impact") showLosses();
  if (mode === "Evidence") showDetail();
}
function updateFollow() {
  const link = $("#map-request");
  if (!link) return;
  link.hidden = true;
  if (!lastFrame || lastFrame.tick !== tick || !selectedRoute || run.meta.mode === "metrics") return;
  const hit = lastFrame.events.some(
    (e) => e.target === selectedRoute && (rootId == null || rootId === e.root),
  );
  link.hidden = !hit;
}
const lossPage = 40;
function showLosses(offset = 0) {
  const panel = $("#detail");
  if (!lastFrame || lastFrame.tick !== tick) {
    panel.textContent = frameError || "Reading this millisecond…";
    return;
  }
  const entries = new Set(graph().workload.map((w) => w.route));
  const downstream = new Set(graph().edges.flatMap((e) => e.calls.map((c) => c.target_route)));
  const byRoute = new Map();
  for (const e of lastFrame.events) {
    const route = e.target;
    if (!byRoute.has(route)) {
      const role = entries.has(route)
        ? downstream.has(route)
          ? "Entry and downstream"
          : "Entry"
        : "Downstream";
      const { attempts, failures, p99_ms } = report().routes[route];
      byRoute.set(route, { route, role, count: 0, reason: "", attempts, failures, p99_ms });
    }
    const r = byRoute.get(route);
    r.count += e.count;
    r.reason += (r.reason ? " · " : "") + prettyEvent(e.kind);
  }
  const rows = [...byRoute.values()].sort((a, b) => b.count - a.count || b.failures - a.failures);
  panel.innerHTML = render(21, {
    tick,
    more: lastFrame.more,
    offset,
    total: rows.length,
    rows: rows.slice(offset, offset + lossPage),
  });
  panel.dataset.offset = offset;
  panel.scrollTop = 0;
}
function displayTrace(data) {
  const prior = $(".lab .wf-scroll"),
    pos = prior?.scrollTop,
    x = prior?.scrollLeft;
  const active = prior?.contains(document.activeElement) ? document.activeElement.dataset.operation : null;
  $("#detail").innerHTML = render(17, { events: data.events, more: data.next_offset != null, tick });
  const next = $(".lab .wf-scroll");
  if (!next) return;
  if (prior) {
    next.scrollTop = pos;
    next.scrollLeft = x;
    if (active) next.querySelector('[data-operation="' + active + '"]')?.focus({ preventScroll: true });
  } else {
    const fault = next.querySelector(".wf-fault");
    if (fault)
      next.scrollTop = Math.max(
        0,
        fault.getBoundingClientRect().bottom - next.getBoundingClientRect().bottom,
      );
  }
}
function showTiming() {
  const c = report().calibration;
  const label = (value) => value[0].toUpperCase() + value.slice(1).replaceAll("_", " ");
  const trials = c.trials.map((trial, i) => {
    const a = c.models[trial.model].assumptions;
    const seed = Number.isSafeInteger(trial.seed) ? " · Seed " + trial.seed : "";
    return row(
      "",
      (i === c.selected_trial ? "Recorded · " : "") + "Trial " + (i + 1),
      a.lead_percent + "% lead · " + a.correlation + " · " + a.fallback_curve + seed,
      num(trial.baseline_failed_requests) + " → " + num(trial.failed_requests) + " failed",
      trial.failed_requests > trial.baseline_failed_requests,
    );
  });
  const checks = Object.entries(c.by_invariant).map(([name, value]) => row("", name, "", label(value)));
  const sections = [group("Failed requests · " + c.baseline + " → " + run.meta.scenario, "", trials)];
  if (checks.length) sections.push(group("Checks", "", checks));
  if (c.next_measurement) sections.push(group("Next measurement", "", [row("", c.next_measurement)]));
  dialog.className = "info";
  dialog.innerHTML = render(5, {
    title: label(c.classification),
    intro:
      "The map replays trial " +
      (c.selected_trial + 1) +
      ". Each trial tests one timing assumption and seed. The fraction of trials that fail does not estimate the probability of an outage." +
      (c.untested_models ? " Untested timing models · " + num(c.untested_models) : ""),
    sections,
  });
  dialog.prepend(button("Close", "close"));
  dialog.showModal();
}
function showDetail() {
  const f = lastFrame;
  const sections = [];
  const v = report().violations[finding];
  if (v)
    sections.push(
      group("Check evidence", "", [
        row(
          "",
          finding,
          v.evidence,
          v.first_ms == null
            ? "Configuration"
            : (v.window_end_ms != null ? "Evaluated at " : "") + num(v.first_ms) + " ms",
          true,
        ),
      ]),
    );
  const rule = contents.raw?.invariants?.invariants.find(
    (r) => "user." + r.name + " " + r.target === finding || r.name === finding,
  );
  if (rule) {
    const gaps = report().insufficient.filter((s) => s.includes(rule.name));
    const summary =
      rule.metric === "success_rate"
        ? "Success ≥ " + rule.min
        : (rule.metric === "latency" ? "p" + rule.percentile + " latency" : rule.metric) + " ≤ " + rule.max;
    sections.push(
      group("Objective", "", [
        row(
          "",
          rule.name,
          rule.target +
            " · " +
            summary +
            " per " +
            rule.window +
            " · " +
            countLabel(Number(rule.min_samples || 1), "sample") +
            " minimum",
          v ? "Failed" : gaps.length ? "Insufficient" : "Passed",
          !!v,
        ),
        ...gaps.map((s) => row("", s)),
      ]),
    );
  }
  if (f) {
    const events = f.events.filter((e) => serviceOf(e.target) === focus);
    if (f.clients.length)
      sections.push(
        group(
          "Callers · current leases and idle sessions",
          "inspect",
          f.clients.map((c) =>
            row(
              c.name,
              c.name,
              num(c.replicas) + " × " + num(c.minimum) + " minimum target",
              num(c.busy) + " leased · " + num(c.idle) + " idle",
            ),
          ),
        ),
      );
    if (events.length)
      sections.push(
        group(
          "Failures on " +
            focus +
            " during this tick" +
            (events.length > 100 ? " · first 100 of " + num(events.length) : "") +
            (f.more ? " · partial recording response" : ""),
          run.meta.mode === "detailed" ? "request" : "service",
          events
            .slice(0, 100)
            .map((e) =>
              row(
                run.meta.mode === "detailed" ? e.root + ":" + e.target : serviceOf(e.target),
                e.target,
                prettyEvent(e.kind),
                run.meta.mode === "detailed" ? "#" + e.root : "×" + num(e.count),
              ),
            ),
        ),
      );
    if (f.live)
      sections.push(
        group(
          "Live operations · " + num(f.live) + " (first 30)",
          "",
          f.requests.map((t) => row("", t)),
        ),
      );
  }
  const actor = contents.resolved.actors?.find((a) => a.name === focus);
  if (actor)
    sections.push(
      group(
        "Recorded configuration",
        "",
        Object.entries(actor)
          .filter(([k]) => !["routes", "operations", "connections"].includes(k))
          .map(([k, v]) => row("", k, "", JSON.stringify(v))),
      ),
    );
  const html = render(5, {
    title: focus,
    intro: f
      ? "At " +
        num(f.tick) +
        " ms · " +
        num(f.busy) +
        " / " +
        num(f.workers) +
        " workers busy · " +
        num(f.queued) +
        " queued"
      : "Recorded configuration",
    sections,
  });
  const pos = $("#detail").scrollTop;
  $("#detail").innerHTML = html;
  $("#detail").scrollTop = pos;
}
function probe() {
  const el = $("#probe"),
    f = lastFrame;
  if (!f || !el) return;
  el.replaceChildren();
  const stat = (label, current, prior) => {
    const text = document.createElement("span");
    text.textContent = label + " ";
    const value = document.createElement("b");
    value.textContent = num(current);
    text.append(value);
    if (pin && prior != null) {
      const d = current - prior;
      const delta = document.createElement("i");
      delta.textContent = (d > 0 ? "+" : "") + num(d);
      text.append(delta);
    }
    el.append(text);
  };
  const tag = document.createElement("b");
  tag.textContent = displayText(f.name) + "  /  " + num(f.tick) + " ms settled";
  el.append(tag);
  if (f.limit) stat("Free sessions", f.limit - f.open, pin ? pin.limit - pin.open : null);
  stat("Busy workers", f.busy, pin?.busy);
  stat("Queued", f.queued, pin?.queued);
  if (pin) {
    const b = button("Δ " + (f.tick - pin.tick) + " ms from " + num(pin.tick) + " ms", "seek", pin.tick);
    b.title = "Jump to pinned frame";
    el.append(b);
  } else if (f.limit) {
    const warm =
      f.refused -
      f.events
        .filter((e) => e.kind === "connection_limit" && serviceOf(e.target) === f.name)
        .reduce((a, e) => a + e.count, 0);
    if (warm > 0 && !f.more) stat("Refused during warm-up", warm, null);
  }
}
function aim(item) {
  const name = item.service || serviceOf(item.route || focus);
  const match = graph().nodes.find((n) => n.id === name);
  finding = item.finding;
  if (match && name !== focus) {
    pin = null;
    focus = name;
  }
  rootId = run.meta.mode === "detailed" ? item.root : null;
  selectedRoute = item.route && match?.routes.includes(item.route) ? item.route : node().routes[0];
  if (item.time != null) tick = atEnd(item.time);
  lens = item.finding
    ? "Evidence"
    : item.kind === "connection_limit"
      ? "Capacity"
      : rootId != null
        ? "Trace"
        : item.route
          ? "Dependencies"
          : "Capacity";
}
async function selectObject(item, view) {
  aim(item);
  lens = view || lens;
  if (!inspecting()) return inspectHere();
  indexPanel?.focus(focus, selectedRoute);
  $(".lab").classList.remove("opened");
  pause();
  plot = null;
  lastFrame = null;
  for (const name of ["#trace", "#probe", "#picture"]) $(name).replaceChildren();
  const token = ++epoch;
  evidenceHeader();
  setLens(lens);
  return replay(token);
}
function hub() {
  const total = graph().nodes.length,
    db = graph().nodes.filter((n) => n.kind === "database").length;
  const count = contents.raw?.scenarios?.scenarios?.find((s) => s.name === run.meta.scenario)?.journeys
    ?.length;
  const block = $("#outcome");
  const { requests, failed_requests: failures } = report();
  const ppm = requests ? (failures * 1_000_000) / requests : 0;
  block.innerHTML = render(20, {
    scenario: run.meta.scenario.replaceAll("_", " "),
    duration: num(run.meta.duration_ms / 1000) + " s",
    requests,
    failures,
    rate: ppm > 0 && ppm < 0.01 ? "<0.01" : ppm.toLocaleString("en-US", { maximumFractionDigits: 2 }),
    scope:
      countLabel(total - db, "service") +
      " · " +
      countLabel(db, "database") +
      (count ? " · " + countLabel(count, "journey") : ""),
  });
  const root = $("#catalog");
  import("./catalog.js")
    .then(({ catalog }) => {
      if (!root.isConnected) return;
      indexPanel = catalog({ root, render, contents, run, focus, select: (i) => selectObject(i) });
      indexPanel.focus(focus, selectedRoute);
    })
    .catch(fail);
  evidenceHeader();
  setLens(lens);
}

function interval() {
  const end = run.meta.end_ms;
  if (full || end <= 140) return [0, end];
  if (!windowMs || tick < windowMs[0] || tick >= windowMs[1]) {
    const left = Math.max(0, Math.min(end - 140, tick - 50));
    windowMs = [left, left + 140];
  }
  return windowMs;
}

async function replay(token) {
  $("#play").disabled = true;
  $("#zoom").textContent = full ? "Zoom to 1 ms" : "Show full run";
  $("#pin").textContent = pin ? "Unpin" : "Pin time";
  $("#pin").disabled = run.meta.mode === "metrics";
  $("#zoom").disabled = run.meta.mode === "metrics" || run.meta.end_ms <= 140;
  $("#first").disabled = !contents.first.length;
  $("#first").textContent =
    contents.first[0]?.kind === "connection_limit" ? "First refusal" : "First failure in run";
  const db = node().kind === "database" && node().replicas === 1;
  const specs = db
    ? [
        { metric: "database.open_connections", service: focus },
        { metric: "database.refused", service: focus },
      ]
    : [{ metric: "simulation.live_operations" }, { metric: "simulation.failed_requests" }];
  const [from, to] = interval();
  await Promise.all([
    seek(tick),
    readSeries({ tracks: specs, from, to }).then((data) => {
      if (token !== epoch) return;
      const step = data.tracks[0].bucket_ms;
      $("#bucket").textContent = step === 1 ? "1 ms resolution" : num(step) + " ms buckets";
      const labels = db ? ["Open sessions", "Refused opens"] : ["All live operations", "All failed requests"];
      plot = {
        start: from,
        end: to,
        step,
        tall: false,
        tracks: data.tracks.map((t, i) => ({
          name: labels[i],
          unit: step === 1 ? "" : i === 0 ? "last" : "per bucket",
          values: t.points.map((p) => p.last ?? p.count),
        })),
      };
      draw();
      $("#play").disabled = false;
    }),
  ]);
}

function draw() {
  if (plot) $("#trace").innerHTML = render(7, { ...plot, tick, pin: pin?.tick ?? null });
}

async function seek(time) {
  const token = ++seekEpoch;
  tick = atEnd(time);
  if (current === "Telemetry") {
    aim({
      service: $("#page [aria-label=service]")?.value,
      route: $("#page [aria-label=route]")?.value || selectedRoute,
    });
    lens = "Capacity";
  }
  if (!inspecting()) return inspectHere();
  workspace?.at(tick);
  updateFollow();
  if (!full && windowMs && (tick < windowMs[0] || tick >= windowMs[1])) {
    plot = null;
    $("#trace").replaceChildren();
    return replay(++epoch);
  }
  $("#clock").value = tick;
  for (const el of document.querySelectorAll("[data-do=step]"))
    el.disabled = atEnd(tick + Number(el.dataset.value)) === tick;
  draw();
  if (run.meta.mode === "metrics") {
    $("#picture").textContent = "Metrics recording · Exact replica state requires replay checkpoints.";

    return;
  }
  frameError = null;
  const key = [run.id, focus, tick].join("/");
  if (!frames.has(key)) {
    if (lens === "Impact") {
      $("#detail").setAttribute("aria-busy", "true");
      showLosses();
    }
    $("#pin").disabled = true;
    $("#probe").setAttribute("aria-busy", "true");
    $("#picture").setAttribute("aria-busy", "true");

    if (pendingFrame) await pendingFrame.catch(() => {});
    if (token !== seekEpoch) return;
    const job = query("frame", { tick, service: focus });
    pendingFrame = job;
    try {
      const result = await job;
      if (token !== seekEpoch) return;
      frames.set(key, result);
    } catch (error) {
      if (token !== seekEpoch) return;
      pause();
      frameError = error.message;
      $("#picture").textContent = error.message;
      lastFrame = null;
      $("#probe").removeAttribute("aria-busy");
      $("#probe").textContent = "Unable to read this frame.";
      if (lens === "Evidence") showDetail();
      if (lens === "Impact") showLosses();

      return;
    } finally {
      if (pendingFrame === job) pendingFrame = null;
      if (token === seekEpoch) {
        $("#picture").removeAttribute("aria-busy");
        $("#detail").removeAttribute("aria-busy");
      }
    }
  }
  $("#picture").removeAttribute("aria-busy");
  $("#detail").removeAttribute("aria-busy");
  const f = frames.get(key);
  if (frames.size > 128) frames.delete(frames.keys().next().value);

  $("#pin").disabled = false;
  $("#probe").removeAttribute("aria-busy");
  lastFrame = f;
  updateFollow();
  if (lens === "Capacity") showCapacity(f);
  if (lens === "Evidence") showDetail();
  if (lens === "Impact") showLosses();
  if (lens === "Trace" && traces.has([run.id, rootId].join("/"))) {
    displayTrace(traces.get([run.id, rootId].join("/")));
  }
  probe();
}

function calls(route) {
  return graph()
    .edges.flatMap((e) =>
      e.calls
        .filter((c) => c.source_route === route && (!c.scenario || c.scenario === run.meta.scenario))
        .map((c) => {
          const notes = [e.protocol, `${e.timeout_ms} ms timeout`, `pool ${e.pool.size}`];
          if (c.after_steps.length) notes.push("after steps " + c.after_steps.map((i) => i + 1).join(", "));
          if (c.probability_ppm !== 1000000) notes.push(`${c.probability_ppm / 10000}%`);
          return {
            ...row(c.target_route, `${c.step + 1}. ${c.target_route}`, notes.join(" · "), `×${c.count}`),
            step: c.step,
          };
        }),
    )
    .sort((a, b) => a.step - b.step);
}
function scenarios() {
  const toolbar = bar(),
    search = document.createElement("input"),
    results = document.createElement("div");
  $("#page").append(results);
  search.type = "search";
  search.placeholder = "Filter traffic by entry route";
  search.setAttribute("aria-label", "Filter traffic");
  toolbar.append(
    search,
    button("Edit scenario", "edit-section", "Scenarios"),
    button("All inputs", "source", "scenarios"),
  );
  if (!graph().workload.some((w) => w.route === journey) && graph().workload.length)
    toolbar.append(button("Back to entry", "journey", entryRoute));
  const refresh = () => {
    results.innerHTML = render(10, {
      name: run.meta.scenario,
      duration: run.meta.duration_ms,
      seed: contents.seed,
      streams: graph().workload.filter((r) =>
        matches(r.route, search.value),
      ),
      calls: calls(journey),
      route: journey,
    });
  };
  search.value = streamFilter;
  search.oninput = () => {
    streamFilter = search.value;
    refresh();
  };
  refresh();
}
function model(scene) {
  const actor = contents.resolved.actors?.find((a) => a.name === focus);
  const related = (e) => e.source === focus || e.target === focus;
  return {
    node: node(),
    nodes: scene ? [] : graph().nodes,
    edges: graph()
      .edges.filter((e) => !scene || related(e))
      .map(({ calls, ...e }) => ({ ...e, steps: calls.length }))
      .sort((a, b) => related(b) - related(a)),
    outcomes: node().routes.map((name) => ({
      name,
      attempts: 0,
      failures: 0,
      p99_ms: null,
      ...report().routes[name],
    })),
    config: scene
      ? Object.entries(actor ?? {})
          .filter(([k]) => !["connections", "routes", "operations", "type", "name"].includes(k))
          .map(([k, v]) => row("", k, JSON.stringify(v)))
      : [],
    active_group: scene ? "" : capability,
    supported: library.capabilities[capability] ?? [],
    workload: graph().workload,
  };
}

function browse() {
  const scene = current === "Scene",
    selected = scene ? focus : capability;
  const routesByService = new Map(graph().nodes.map((n) => [n.id, n.routes]));
  const items = scene
    ? graph().nodes.map((n) => row(n.id, n.id, n.kind, n.replicas + "×"))
    : Object.entries(library.capabilities).map(([k, v]) => row(k, k, "", v.length));
  items.sort((a, b) => Number(b.id === selected) - Number(a.id === selected));
  const filtered = items.filter((i) =>
    matches(
      [i.label, i.note, ...(scene ? routesByService.get(i.id) : library.capabilities[i.id])].join(" "),
      filter,
    ),
  );
  $("#page .split")?.remove();
  $("#page").insertAdjacentHTML(
    "beforeend",
    render(8, {
      query: filter,
      caption: scene ? "Find service or route" : "Find capability",
      selected,
      action: scene ? "service" : "cap",
      items: filtered,
      model: model(scene),
    }),
  );
  const toolbar = document.createElement("div");
  toolbar.className = "toolbar";
  if (scene)
    toolbar.append(
      button("Replay at " + num(tick) + " ms", "page", "Replay"),
      button("Telemetry", "serviceMetric"),
    );
  toolbar.append(button("View inputs", "source", "scene"));
  $("article").prepend(toolbar);
  if (scene) {
    const peers = {
      name: focus,
      replicas: node().replicas,
      callers: graph()
        .edges.filter((e) => e.target === focus)
        .map((e) => e.source),
      targets: graph()
        .edges.filter((e) => e.source === focus)
        .map((e) => e.target),
    };
    if ([focus, ...peers.callers, ...peers.targets].every((n) => n.length <= 19))
      $("article>p").insertAdjacentHTML("afterend", render(11, peers));
  }
}

async function failures(token) {
  const result = await query("events", { offset, ...(target ? { target } : {}) });
  if (token !== epoch) return;
  const routes = Object.entries(report().routes)
    .filter(([, v]) => v.failures)
    .map(([r, v]) =>
      row(
        r,
        r,
        Object.entries(v.reasons)
          .map(([k, n]) => k + " × " + num(n))
          .join(" · "),
        num(v.failures) + " / " + num(v.attempts),
        true,
      ),
    );
  const select = options(
    [["", "Events · all routes"], ...routes.map((r) => [r.label, r.label])],
    target,
    "Filter events",
  );
  select.onchange = () => {
    offset = 0;
    target = select.value;
    navigate("Failures");
  };
  bar().append(select, button("Edit invariants", "edit-section", "Invariants"));
  pane(
    render(9, {
      ...report(),
      routes,
      violations: Object.entries(report().violations).map(([name, v]) => ({ name, ...v })),
      events: result.events,
      offset,
      next: result.next_offset,
    }),
  );
  if (offset) $("article section:last-of-type").scrollIntoView();
}

async function telemetry(token) {
  const toolbar = bar();
  const chooser = options(
    library.metrics.map((m) => [m.metric, m.metric]),
    metric,
    "Metric",
  );
  chooser.onchange = () => {
    metric = chooser.value;
    navigate("Telemetry");
  };
  toolbar.append(chooser);
  const meta = library.metrics.find((m) => m.metric === metric);
  const panel = document.createElement("article");
  $("#page").append(panel);
  const controls = {};
  function select(key, values, selected) {
    const el = options(
      values.map((v) => [String(v), key + " · " + v]),
      String(selected),
      key,
    );
    controls[key] = el;
    toolbar.append(el);
  }
  if (meta.labels.includes("route")) {
    const values = graph().nodes.flatMap((n) => n.routes);
    select("route", values, selectedRoute);
  } else if (meta.labels.includes("service")) {
    const values = graph()
      .nodes.filter((n) =>
        metric.startsWith("database.")
          ? n.kind === "database"
          : !metric.startsWith("pool.") || graph().edges.some((e) => e.source === n.id),
      )
      .map((n) => n.id);
    if (!values.length) {
      panel.textContent = "This scene has no matching resources.";
      return;
    }
    select("service", values, focus);
    controls.service.onchange = () => {
      aim({ service: controls.service.value });
      navigate("Telemetry");
    };
    const owner = graph().nodes.find((n) => n.id === controls.service.value);
    if (meta.labels.includes("replica"))
      select(
        "replica",
        Array.from({ length: owner.replicas }, (_, i) => i),
        0,
      );
    if (meta.labels.includes("destination"))
      select(
        "destination",
        graph()
          .edges.filter((e) => e.source === owner.id)
          .map((e) => e.target),
      );
  }
  if (meta.labels.includes("status"))
    select("status", [
      "failed",
      "2xx",
      "3xx",
      "4xx",
      "5xx",
      "ok",
      "connection_limit",
      "timeout",
      "cancelled",
      "downstream",
      "unavailable",
      "queue_full",
      "acquire_timeout",
      "pool_full",
    ]);
  const fields = {
    gauge: ["max", "last", "min", "mean"],
    counter: ["count"],
    rate: ["rps", "count"],
    histogram: ["p99", "p50", "p90", "p95", "p999", "max", "count"],
    ratio: ["ratio", "numerator", "denominator"],
  }[meta.kind];
  select("statistic", fields);
  let generation = 0;
  async function refresh() {
    const seq = ++generation;
    const spec = { metric };
    if (controls.route && controls.route.value !== selectedRoute) aim({ route: controls.route.value });
    for (const [k, el] of Object.entries(controls))
      if (k !== "statistic") spec[k] = k === "replica" ? +el.value : el.value;
    const stat = controls.statistic.value;
    const from = 0,
      to = run.meta.end_ms;
    panel.textContent = "Reading recorded buckets…";
    plot = null;
    try {
      const {
        tracks: [series],
      } = await readSeries({ tracks: [spec], from, to });
      if (token !== epoch || seq !== generation) return;
      const pts = series.points;
      const heading = render(5, {
        title: metric,
        intro: `${meta.kind} · ${stat} · ${series.bucket_ms} ms buckets · ${series.source}. Select a point for exact replay or a row for the interval start.`,
        sections: [],
      });
      panel.innerHTML = heading;
      const trace = document.createElement("div");
      trace.id = "trace";
      panel.append(trace);
      plot = {
        start: from,
        end: to,
        step: series.bucket_ms,
        tall: true,
        tracks: [
          {
            name: stat,
            unit:
              stat === "count"
                ? meta.kind === "rate"
                  ? "outcomes"
                  : meta.kind === "counter"
                    ? meta.unit
                    : "observations"
                : stat === "numerator"
                  ? metric === "route.amplification"
                    ? "attempts"
                    : "initial operations"
                  : stat === "denominator"
                    ? metric === "route.amplification"
                      ? "initial calls"
                      : "ingress requests"
                    : meta.unit,
            values: pts.map((p) => p[stat] ?? null),
          },
        ],
      };
      draw();
      if (meta.kind === "counter") {
        const b = button("Hide zero intervals", "intervals");
        b.onclick = () => {
          const show = b.getAttribute("aria-pressed") === "true";
          b.setAttribute("aria-pressed", String(!show));
          b.textContent = show ? "Hide zero intervals" : "Show all intervals";
          for (const [i, el] of panel.querySelectorAll("[data-do=seek]").entries())
            el.hidden = !show && pts[i][stat] === 0;
        };
        panel.append(b);
      }
      panel.insertAdjacentHTML(
        "beforeend",
        render(5, {
          title: "",
          intro: "",
          sections: [
            group(
              "Recorded intervals · end exclusive",
              "seek",
              pts.map((p) =>
                row(
                  p.start_ms,
                  `${num(p.start_ms)}–${num(p.end_ms)} ms`,
                  meta.kind === "gauge"
                    ? `Minimum ${num(p.min)} · Mean ${num(p.mean)} · Maximum ${num(p.max)}`
                    : meta.kind === "histogram"
                      ? `${num(p.count)} observations · p50 ${num(p.p50)} · p99 ${num(p.p99)}`
                      : "",
                  num(p[stat]),
                ),
              ),
            ),
          ],
        }),
      );
    } catch (e) {
      if (token === epoch && seq === generation) panel.textContent = e.message;
    }
  }
  for (const [key, el] of Object.entries(controls)) if (key !== "service") el.onchange = refresh;
  return refresh();
}

async function compare(token) {
  const root = $("#page");
  const { comparison } = await import("./instrument.js");
  if (epoch !== token) return;
  return comparison({
    render,
    query,
    run,
    before,
    library,
    contents,
    root,
    selectedRoute,
    select: (id) => {
      before = id;
      navigate("Compare");
    },
    open: (id) => openRun(id, true),
  });
}

async function edit(service, source = false, section) {
  leaveNetwork();
  const previous = current;
  const priorInspector = inspecting();
  const token = ++epoch;
  seekEpoch++;
  current = "Build";
  $("#status").textContent = "Opening local copy…";
  const { build } = await import("./build.js");
  if (token !== epoch) return;
  await build({
    query,
    render,
    run,
    library,
    contents,
    sectionName: section,
    selectedRoute,
    focus: source ? focus : service || focus,
    tab: source ? service : "scene",
    source,
    rule: !service && finding,
    exit: async () => {
      await navigate(previous);
      if (priorInspector) await inspectHere();
    },
    finish: async (id) => {
      library = await query("library");
      target = "";
      offset = 0;
      (await import("./system.js")).showResult(library.runs[id].meta.scenario);
      await openRun(id, true);
    },
  });
}
function find() {
  dialog.className = "";
  dialog.innerHTML = "";
  const field = document.createElement("input");
  field.type = "search";
  field.placeholder = "Find a view, service or route…";
  field.setAttribute("aria-label", "Find");
  dialog.append(field);
  const choices = [
    ...pages.map((p) => [p, "page", p]),
    ...graph().nodes.flatMap((n) => [[n.id, "service", n.id], ...n.routes.map((r) => [r, "route", r])]),
  ];
  const results = document.createElement("div");
  dialog.append(results);
  field.oninput = () => {
    results.replaceChildren();
    for (const [label, action, id] of choices
      .filter(([k]) => matches(k, field.value))
      .slice(0, 12)) {
      const el = button(label, action, id);
      el.className = "item";
      results.append(el);
    }
  };
  field.onkeydown = (e) => {
    if (e.key === "Enter") dialog.querySelector("button")?.click();
  };
  field.oninput();
  dialog.showModal();
  field.focus();
}
dialog.addEventListener("click", (e) => {
  if (e.target !== dialog) return;
  const bounds = dialog.getBoundingClientRect();
  if (
    e.clientX < bounds.left ||
    e.clientX > bounds.right ||
    e.clientY < bounds.top ||
    e.clientY > bounds.bottom
  )
    dialog.requestClose();
});
document.addEventListener("click", async (e) => {
  if (
    $(".lab.opened") &&
    !e.composedPath().includes($("#library")) &&
    !e.target.closest("[data-do=catalog],[data-do=dismiss]")
  ) {
    $(".lab").classList.remove("opened");
    return;
  }
  const el = e.target.closest("[data-do]");
  if (!el) return;
  const { do: action, value } = el.dataset;
  if (dialog.open && action !== "close") dialog.close();
  if (action !== "play") pause();
  switch (action) {
    case "lossPage":
      return showLosses(+$("#detail").dataset.offset + Number(value) * lossPage);
    case "lens":
      return setLens(value);
    case "request": {
      const [id, route] = value.split(":");
      return selectObject({ route, root: Number(id) });
    }
    case "route":
      return selectObject({ route: value });
    case "finding": {
      const target = value.split(" ").at(-1),
        v = report().violations[value];
      const service = graph().nodes.some((n) => n.id === target)
        ? target
        : serviceOf(target).replace(/-\d+$/, "");
      return selectObject({ finding: value, route: target, service, time: v?.first_ms });
    }

    case "pin":
      if (!lastFrame || lastFrame.tick !== tick || lastFrame.name !== focus) return;
      pin = pin ? null : lastFrame;
      $("#pin").textContent = pin ? "Unpin" : "Pin time";
      probe();
      draw();
      return;
    case "dismiss":
      return dismissInspector();
    case "catalog": {
      const opened = $(".lab").classList.toggle("opened");
      if (opened) $("#catalog input[type=search]")?.focus();
      else $(".compact").focus();
      return;
    }
    case "play":
      return play();
    case "operation":
      aim({ route: value });
      metric = "route.rps";
      return navigate("Telemetry");
    case "actor":
      aim({ service: value });
      (await import("./system.js")).locate(run.meta.scenario, value);
      return navigate("Investigate");
    case "system":
      return navigate("Investigate");
    case "page":
      if (value === "Investigate" && current === "Investigate" && $(".net-map")) {
        dismissInspector();
        return;
      }
      if (value === "Replay") return inspectHere();
      target = "";
      offset = 0;
      return navigate(value);
    case "step":
      return seek(tick + Number(value));
    case "seek":
      return seek(+value);
    case "first": {
      const first = contents.first[0];
      windowMs = null;
      return selectObject(
        { route: first.target, service: serviceOf(first.target), time: first.tick_ms, root: first.root },
        lens === "Trace" ? "Trace" : "Capacity",
      );
    }
    case "zoom":
      full = !full;
      windowMs = null;
      plot = null;
      $("#trace").replaceChildren();
      return replay(++epoch);
    case "service":
      aim({ service: value });
      return navigate("Scene");
    case "serviceMetric":
      metric = node().kind === "database" ? "database.open_connections" : "replica.inflight";
      return navigate("Telemetry");
    case "cap":
      capability = value;
      return navigate("Capabilities");
    case "journey":
      if (el.classList.contains("stream")) entryRoute = value;
      journey = value;
      await navigate("Scenarios");
      return;
    case "inspect":
    case "stats":
    case "events": {
      if (el.classList.contains("subject")) await seek(contents.first[0].tick_ms);
      const f = lastFrame;
      if (!f || f.name !== focus || f.tick !== tick) return;
      const name = value || focus;
      const client = f.clients.find((c) => c.name === name);
      const details = client
        ? [
            row("", "Open sessions", "Each replica has its own pool.", num(client.busy + client.idle)),
            row("", "Leased", "", num(client.busy)),
            row("", "Idle", "Idle sessions still occupy database slots.", num(client.idle)),
            row(
              "",
              "Minimum target",
              "Warm-up can miss this target.",
              client.replicas + " × " + client.minimum,
            ),
          ]
        : [
            row("", "Busy workers", "", num(f.busy) + " / " + num(f.workers)),
            row("", "Queued", "", num(f.queued)),
            ...f.clients.map((c) =>
              row(
                c.name,
                c.name,
                num(c.busy) + " leased · " + num(c.idle) + " idle",
                num(c.busy + c.idle) + " open",
              ),
            ),
          ];
      const rows = f.events
        .filter((e) => serviceOf(e.target) === focus)
        .slice(0, 100)
        .map((e) =>
          row(
            run.meta.mode === "detailed" ? e.root + ":" + e.target : "",
            e.target,
            prettyEvent(e.kind),
            run.meta.mode === "detailed" ? "Request #" + num(e.root) : num(e.count),
          ),
        );
      dialog.innerHTML = render(5, {
        title: name,
        intro: "Recorded state at " + num(f.tick) + " ms",
        sections: [
          ...(action === "events" ? [] : [group("Capacity", "inspect", details)]),
          ...(rows.length
            ? [
                group(
                  focus +
                    " failures at this tick" +
                    (f.more || rows.length === 100 ? " · partial results" : ""),
                  "request",
                  rows,
                ),
              ]
            : []),
          ...(!client && f.live
            ? [
                group(
                  "Live operations · " + num(f.live) + " (up to 30 shown)",
                  "",
                  f.requests.map((r) => row("", r)),
                ),
              ]
            : []),
        ],
      });
      dialog.className = "info";
      const head = document.createElement("div");
      head.className = "row";
      head.append(
        button("Close", "close"),
        button("Inspect service", "service", name),
        button("Edit " + name, "edit", name),
      );
      head.lastChild.className = "primary push";
      dialog.prepend(head);
      dialog.showModal();
      return;
    }
    case "explore": {
      dialog.className = "menu";
      dialog.replaceChildren(...pages.map((p) => button(p, "page", p)));
      dialog.showModal();
      return;
    }
    case "event": {
      const [time, route, request] = value.split(":");
      const fromTrace = !!el.closest(".waterfall");
      return selectObject(
        { time: +time, route, root: fromTrace ? rootId : request ? +request : null },
        fromTrace || !request ? "Capacity" : "Trace",
      );
    }
    case "offset":
      offset = +value;
      return navigate("Failures");
    case "edit":
      return edit(
        el.id === "edit-here"
          ? value
          : value ||
              $("#net-panel")?.dataset.actor ||
              $("#service-panel .local-title h2")?.textContent ||
              focus,
      );
    case "edit-section":
      return edit(focus, false, value);
    case "source":
      return edit(value, true);
    case "find":
      workspace?.pause();
      return find();
    case "close":
      return dialog.close();
  }
});
document.addEventListener("input", (e) => {
  if (e.target.id !== "filter") return;
  const cursor = e.target.selectionStart;
  filter = e.target.value;
  browse();
  $("#filter").focus();
  $("#filter").setSelectionRange(cursor, cursor);
});
document.addEventListener("change", (e) => {
  if (e.target.id === "runs") {
    target = "";
    offset = 0;
    openRun(+e.target.value, true);
  }
  if (e.target.id === "clock") {
    pause();
    seek(+e.target.value);
  }
});
document.addEventListener("keydown", (e) => {
  if (dialog.open || current === "Build" || e.defaultPrevented) return;
  if (e.key === "Escape" && inspecting()) {
    e.preventDefault();
    if ($(".lab.opened")) $(".lab").classList.remove("opened");
    else dismissInspector();
    return;
  }
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    workspace?.pause();
    pause();
    find();
    return;
  }
  if (e.target.matches("input,textarea,select")) return;
  if (inspecting() && e.key === "/" && !e.defaultPrevented) {
    e.preventDefault();
    $(".lab").classList.add("opened");
    $("#catalog input[type=search]")?.select();
    return;
  }
  if (e.target.matches("g[role=button]") && ["Enter", " "].includes(e.key)) {
    e.preventDefault();
    e.target.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    return;
  }
  if (inspecting() && e.key === " " && e.target.matches("body,main")) {
    e.preventDefault();
    play();
    return;
  }
  if (inspecting() && ["ArrowLeft", "ArrowRight"].includes(e.key)) {
    e.preventDefault();
    pause();
    seek(tick + (e.key === "ArrowLeft" ? -1 : 1) * (e.shiftKey ? 10 : 1));
  }
});
let drag, scheduled;
function point(x) {
  const pos = (x - drag.left) / drag.width;
  const next = atEnd(
    Math.max(drag.start, Math.min(drag.end - 1, Math.floor(drag.start + pos * (drag.end - drag.start)))),
  );
  if (current === "Telemetry") {
    drag = null;
  }
  if (next !== tick || current === "Telemetry") seek(next);
}
document.addEventListener("pointerdown", (e) => {
  const el = e.target.closest(".plot");
  if (!el || !plot || e.button !== 0) return;
  pause();
  const { left, width } = el.getBoundingClientRect();
  drag = { left, width, start: plot.start, end: plot.end };
  point(e.clientX);
});
document.addEventListener("pointermove", (e) => {
  if (!drag) {
    const el = e.target.closest(".plot");
    if (el && plot) {
      const rect = el.getBoundingClientRect();
      const ms = Math.min(
        plot.end - 1,
        plot.start + Math.floor(((e.clientX - rect.left) / rect.width) * (plot.end - plot.start)),
      );
      const index = Math.floor((ms - plot.start) / plot.step);
      const from = plot.start + index * plot.step;
      const time =
        plot.step === 1
          ? num(ms) + " ms"
          : num(from) + "–" + num(Math.min(plot.end, from + plot.step)) + " ms";
      el.title = time + " · " + plot.tracks.map((t) => t.name + " " + num(t.values[index])).join(" · ");
    }
    return;
  }
  cancelAnimationFrame(scheduled);
  scheduled = requestAnimationFrame(() => {
    if (drag) point(e.clientX);
  });
});
for (const event of ["pointerup", "pointercancel"])
  document.addEventListener(event, (e) => {
    if (drag && event === "pointerup") point(e.clientX);
    drag = null;
  });
async function start() {
  const [module, lib] = await Promise.all([
    WebAssembly.instantiateStreaming(fetch("/ui.wasm")),
    query("library"),
  ]);
  wasm = module.instance.exports;
  wasm.__wasm_call_ctors?.();
  library = lib;
  await openRun(library.runs.length - 1);
}
start().catch(fail);
