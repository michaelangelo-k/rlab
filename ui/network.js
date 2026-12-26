import { investigate } from "./investigate.js";
import { indexMotion, windowText, pressure, recent, clock } from "./playhead.js";
import { serviceEvidence, operationNote } from "./service-evidence.js";
import { selectionFor, locate, activity, remember, method, serviceSearch } from "./system.js";
import { cityName, roleName, serviceName, operationName } from "./display.js";
import { territory, alignTrees } from "./territory.js";
import { viewport } from "./canvas.js";
import { corridors, neighborhood } from "./paths.js";
import { indexLinks, connections, scopeLinks, layered, pairId, keyFor } from "./connections.js";

const count = (n, label) => n.toLocaleString("en-US") + " " + label + (n === 1 ? "" : "s");
const sum = (values, key) => values.reduce((v, r) => v + r[key], 0);
const pad = (r) => (r.length === 1 ? "0" + r : r);
const seconds = (t) => Math.floor(t / 60000) + ":" + pad(String((t / 1000) % 60));
const emptyView = () => ({ actor: "", depth: 0, dir: "both", camera: {} });
const serviceView = (actor) => ({ ...emptyView(), actor });
const value = (e) => e.calls ?? e.config.reduce((s, c) => s + c.calls.length, 0);
const ranked = (a, b) =>
  value(b) - value(a) || a.source.localeCompare(b.source) || a.target.localeCompare(b.target);
const distinct = (edges) => new Set(edges.flatMap((e) => [e.source, e.target]));
const cap = 80;
const peerLabel = (id, actor) => (cityName(id) === cityName(actor) ? roleName(id) : serviceName(id));
const linkNote = ({ source, target }) => {
  const city = cityName(source);
  if (city && city !== cityName(target)) return city + " → " + serviceName(target);
  return ["→ " + peerLabel(target, source), city].filter(Boolean).join(" · ");
};
let sample;

// Each recording has its own model. All the matched recordings share one
// observed call graph. Neither a brush nor an operation changes its layout.
export async function system({
  page,
  render,
  query,
  row,
  num,
  dialog,
  run,
  contents,
  study,
  active,
  back,
  register,
  replay,
  inspect,
  timing,
  dismiss,
  telemetry,
}) {
  const $ = (s) => page.querySelector(s),
    key = run.meta.scenario,
    shared = selectionFor(key);
  const observed = study && shared.observed,
    graph = contents.graph;
  const s = (shared.graph ??= { min: 1, slow: false, view: emptyView(), stack: [], from: 0, to: 180000 });

  if (s.observed !== observed) {
    s.observed = observed;
    s.stack = [];
    s.view = { ...s.view, camera: {}, tab: null, scroll: 0, chain: null };
  }
  if (shared.touched && shared.actor !== s.sharedActor) {
    s.view = serviceView(shared.actor);
    s.stack = [];
  }
  if (!observed && s.run !== run.id) {
    s.run = run.id;
    if (!graph.nodes.some((n) => n.id === s.view.actor)) {
      s.view = emptyView();
      s.stack = [];
    }
  }
  page.textContent = "Laying out services…";
  if (observed && !sample) {
    const [meta, all] = await Promise.all([query("sample"), query("network", { from: 0, to: 180000 })]);
    const nodes = meta.rows.map((r) => ({ id: r.name }));
    sample = { meta, edges: all.edges, layout: territory(nodes, all.edges) };
  }
  if (!active()) return;
  const full = observed ? sample.edges : connections(graph.edges);
  const layout = observed
    ? sample.layout
    : territory(
        graph.nodes,
        full.map((e) => ({ source: e.source, target: e.target, calls: 1 })),
      );
  const leaders = new Set(layout.groups.map((g) => g.lead));
  if (!observed && alignTrees(layout.nodes, full)) {
    const callers = new Set(full.map((e) => e.source));
    leaders.clear();
    for (const n of layout.nodes) if (!callers.has(n.id)) leaders.add(n.id);
  }
  const configs = new Map(graph.nodes.map((n) => [n.id, n]));
  const nodes = layout.nodes.map((n) => {
    const config = configs.get(n.id);
    const failures = observed
      ? 0
      : config.routes.reduce((sum, r) => sum + (contents.report.routes[r]?.failures || 0), 0);
    return { ...n, lead: leaders.has(n.id), failed: failures };
  });
  const ids = new Set(nodes.map((n) => n.id));
  const meta = observed ? sample.meta : null;
  const all = () => s.from === 0 && s.to === meta.duration;
  const interval = () => ({ from: s.from, to: s.to });
  const span = () => seconds(s.from) + " – " + seconds(s.to);
  if (observed) {
    if (shared.sample.pin != null) {
      s.from = shared.sample.pin * shared.sample.width;
      s.to = s.from + shared.sample.width;
    } else if (s.to - s.from === meta.width) {
      s.from = 0;
      s.to = meta.duration;
    }
  }
  const flags = observed ? meta.bins.map((_, i) => Number(meta.rows.some((r) => r.slow[i]))) : [];
  const title = ["Grandstand-Tickets", "Grandstand-Streaming"].includes(run.meta.scenario)
    ? "Grandstand"
    : "Simulation";
  page.innerHTML = render(28, { title, study, observed, bins: meta?.bins ?? [], alerts: flags });
  const search = $(".net-search input"),
    panel = $("#net-panel");
  const cities = new Set(nodes.map((n) => cityName(n.id)).filter(Boolean));
  panel.classList.toggle("city-services", cities.size > 0);
  let edges,
    index,
    lookup,
    filtered,
    total,
    grid,
    answers,
    started = 0,
    stamp = 0,
    currentRows,
    rowsShown,
    dead = false;
  let changed = "",
    investigation;
  let events = [],
    fan,
    dock,
    tracks,
    visibleGroup,
    bin = 0,
    playing = false,
    layer = "all";
  const c = contents.report.calibration;
  if (!observed && c?.selected_trial != null) {
    const summary = document.createElement("button");
    summary.id = "timing-trial";
    summary.title = "Compare timing assumptions";
    summary.textContent =
      "Trial " +
      (c.selected_trial + 1) +
      " of " +
      c.trials.length +
      " · " +
      c.classification.replaceAll("_", " ");
    summary.onclick = () => {
      dock?.pause();
      timing();
    };
    $("#net-count").after(summary);
  }
  const grants = (e) => (tracks ? (tracks.links.get(keyFor(e))?.grants[bin] ?? 0) : value(e));
  const moment = () => (tracks ? windowText(tracks, bin) : "");
  function snapshot() {
    const snap = $("#snapshot");
    if (!snap || !tracks) return;
    const v = s.view,
      id = panel.dataset.actor;
    const actor = tracks.services.get(id);
    const pool = tracks.links.get(v.edge);
    const metric = (label, text, bad = false) => row("", label, "", String(text), bad);
    if (search.value || v.finding || (v.destination && !pool) || (!pool && !actor)) return;
    const values = pool
      ? [
          metric("Grants", num(pool.grants[bin])),
          metric("Peak leases", num(pool.busy[bin]) + " / " + num(pool.limit)),
          metric("Waiting", num(pool.waiting[bin]), pool.waiting[bin] > 0),
          metric("Full", num(pool.full[bin]) + " ms", pool.full[bin] > 0),
        ]
      : [
          metric("Outcomes", num(actor.calls[bin])),
          metric("Failed", num(actor.failed[bin]), actor.failed[bin] > 0),
          metric(
            "Busy workers",
            num(actor.inflight[bin]) + (actor.workers[bin] == null ? "" : " / " + num(actor.workers[bin])),
          ),
          metric("Queued", num(actor.queue[bin]), actor.queue[bin] > 0),
          metric("Full", num(actor.workerFull[bin]) + " ms"),
          configs.get(id)?.kind === "database"
            ? metric("Refused", num(actor.refused[bin]), actor.refused[bin] > 0)
            : metric("Granted out", num(index.get(id).out.reduce((total, e) => total + grants(e), 0))),
        ];
    snap.innerHTML = render(25, values);
    const title = document.createElement("b");
    title.textContent = moment() + " · peaks per replica";
    snap.prepend(title);
  }
  function showFrame(i, running, dragging) {
    bin = i;
    playing = running;
    investigation?.change(i, running);
    if (fan) drawFan(true);
    map.showTime(tracks, bin, playing && !fan, layer);
    snapshot();
    if (!grid) return;
    if (s.view.tab === "live" && (!s.view.actor || search.value) && currentRows) {
      if (running || dragging) updateRows();
      else filterNames();
    } else if (currentRows?.action === "edge") updateRows();
    if ($("#net-key") && !fan && !s.view.actor) $("#net-key").textContent = legend();
  }
  const legend = () =>
    ({
      all: "Flow by lease grants",
      queue: "Queued workers & pool waiters",
      pools: "Full pools & waiters",
      failed: "Services with failed operations",
    })[layer];
  function livePair(id) {
    const r = tracks.services.get(id);
    if (!r) return [0, 0];
    return [layer === "queue" ? r.queue[bin] : r.calls[bin], r.failed[bin]];
  }
  function updateRows() {
    for (const el of grid.querySelectorAll(".net-row")) {
      const a = el.lastElementChild?.previousElementSibling,
        b = el.lastElementChild;
      if (el.dataset.pressure) {
        const state = recent(events[+el.dataset.pressure], bin);
        a.textContent = clock(state.at * tracks.width);
        b.textContent = state.label;
        b.classList.toggle("alert", state.active);
      } else if (el.dataset.node) {
        const [left, right] = livePair(el.dataset.node);
        a.textContent = num(left);
        b.textContent = num(right);
        b.classList.toggle("alert", right > 0);
      } else if (el.dataset.edge) {
        const m = tracks.links.get(el.dataset.edge);
        if (!m) continue;
        a.textContent = num(m.grants[bin]);
        b.textContent = num(m.busy[bin]) + " / " + num(m.limit);
        b.classList.toggle("alert", m.full[bin] > 0);
      }
    }
  }
  function highlight(choice) {
    layer = choice;
    for (const b of page.querySelectorAll("[data-layer]"))
      b.setAttribute("aria-pressed", b.dataset.layer === layer);
    if (!s.view.actor) {
      s.view.tab = "live";
      s.view.scroll = 0;
    }
    paint();
  }
  const map = viewport(page, (hit, operationId) => {
    if (investigation?.selectMap(hit, operationId)) return;
    if (typeof hit === "string") pickNode(hit);
    else pickEdge(hit);
  });
  const valid = () => !dead && active();
  const rail = $("#net-rail");
  const observer = new ResizeObserver(drawFan);
  observer.observe(rail);
  function drawFan(keepScroll = false) {
    if (!fan || !rail.clientWidth) return;
    const { node, dir, selected } = fan;
    function branches(links, inbound) {
      return links
        .slice()
        .sort(ranked)
        .map((e) => ({
          key: keyFor(e),
          peer: peerLabel(inbound ? e.source : e.target, node.id),
          volume: observed || tracks ? grants(e) : 0,
          slow: e.slow || 0,
        }));
    }
    const previousLeft = rail.scrollLeft;
    const city = cityName(node.id);
    rail.classList.toggle("city-services", !!city);
    rail.innerHTML = render(31, {
      actor: roleName(node.id),
      callers: dir === "out" ? [] : branches(node.in, true),
      callees: dir === "in" ? [] : branches(node.out, false),
      observed,
      selected,
      width: rail.clientWidth,
      height: rail.clientHeight,
    });
    if (city) {
      const title = rail.querySelector(".fan-title");
      const location = title.cloneNode(false);
      location.setAttribute("class", "fan-city");
      location.setAttribute("dy", "-20");
      location.textContent = city;
      title.before(location);
      title.ownerSVGElement.setAttribute("aria-label", "Direct connections for " + serviceName(node.id));
    }
    if (tracks) {
      for (const b of rail.querySelectorAll(".branch")) {
        const e = tracks.links.get(b.dataset.edge);
        if (!e) continue;
        const target = tracks.services.get(e.target),
          caller = tracks.services.get(e.source);
        const failed = target.failed[bin] || caller.failed[bin],
          waiting = e.waiting[bin],
          full = e.full[bin];
        const queued = target.queue[bin] || caller.queue[bin] || waiting;
        const active =
          layer === "failed" ? failed : layer === "queue" ? queued : layer === "pools" ? full || waiting : 1;
        b.classList.toggle("quiet", !active);
        if (active)
          b.dataset.tone =
            layer === "failed" && failed
              ? "failed"
              : waiting || (layer === "queue" && queued)
                ? "queue"
                : full
                  ? "full"
                  : "";
        b.querySelector("title").textContent +=
          " · " + num(e.busy[bin]) + " / " + num(e.limit) + " leases · " + num(waiting) + " waiting";
      }
    }
    if (keepScroll === true) rail.scrollLeft = previousLeft;
    else if (rail.scrollWidth > rail.clientWidth)
      rail.scrollLeft =
        (rail.scrollWidth - rail.clientWidth) *
        (dir === "out" || !node.in.length ? 0 : dir === "in" || !node.out.length ? 1 : 0.5);
  }
  function pointTo(target) {
    const b = target?.closest(".net-row,.branch");
    if (b?.dataset.pressure) {
      const event = events[+b.dataset.pressure];
      return map.peek(event.actor?.name || lookup.get(keyFor(event.edge)));
    }
    if (b?.dataset.chain != null) {
      map.peek(matched[+b.dataset.chain].nodes);
      return;
    }
    const id = b?.dataset.node;
    const eid = b?.dataset.edge;
    if (fan) {
      for (const el of rail.querySelectorAll(".branch"))
        el.classList.toggle("lit", !!eid && eid === el.dataset.edge);
      rail.classList.toggle("lit", !!eid);
    } else if (!target?.closest("canvas")) map.peek(id || lookup?.get(eid));
  }
  for (const root of [panel, rail]) {
    root.onpointerover = root.onfocusin = (e) => pointTo(e.target);
    root.onpointerleave = root.onfocusout = () => pointTo(null);
  }
  function stop() {
    dead = true;
    investigation?.stop();
    dock?.stop();
    map.close();
    observer.disconnect();
    document.removeEventListener("keydown", keyDown);
    page.onclick = null;
  }
  let pendingEvent;
  register(stop, {
    pause: () => dock?.pause?.(),
    interval: () => tracks && { start: bin * tracks.width, width: tracks.width, service: s.view.actor },
    at(time) {
      dock?.pause?.();
      if (!investigation?.pinned() && tracks && Math.floor(time / tracks.width) !== bin)
        dock.seek(Math.floor(time / tracks.width));
    },
    locateEvent(event) {
      if (investigation) investigation.fromState(event);
      else pendingEvent = event;
    },
  });
  const item = (id, label, qty = "", metric = "", sub = "", alert = false, actor = "", strength = 0) => ({
    id,
    label,
    qty: String(qty),
    metric: String(metric),
    sub,
    alert,
    color: actor ? 1 + (index.get(actor).group % 8) : 0,
    strength,
  });
  function sync(actor) {
    s.sharedActor = actor || shared.actor;
    if (actor) {
      locate(key, actor);
      shared.touched = true;
    }
  }
  const kind = (v) =>
    v.edge ? "edge" : v.destination ? "path" : v.finding ? "find" : v.actor ? "node" : "index";
  const label = (v) =>
    ({
      edge: "Link",
      path: "Shortest paths",
      find: "Find path",
      node: serviceName(v.actor),
      index: "Services",
    })[kind(v)];
  function push(next) {
    s.view.scroll = $(".net-scroll")?.scrollTop || 0;
    s.stack.push(s.view);
    if (s.stack.length > 32) s.stack.shift();
    s.view = next;
    search.value = "";
    paint(true);
    if (matchMedia("(max-width:800px)").matches && s.view.actor && !s.view.finding)
      $(".net-side").scrollIntoView({ block: "start" });
  }
  function resetIndex() {
    s.view = emptyView();
    s.stack = [];
    search.value = "";
    paint();
  }
  function previous() {
    s.view = s.stack.pop() ?? emptyView();
    search.value = "";
    paint();
    if (matchMedia("(max-width:800px)").matches && s.view.actor && !s.view.finding)
      $(".net-side").scrollIntoView({ block: "start" });
  }
  function expand(toggle) {
    page.classList.toggle("expanded", toggle);
    const b = $("#net-full");
    b.setAttribute("aria-pressed", String(toggle));
    b.title = toggle ? "Show inspector" : "Expand graph";
    b.setAttribute("aria-label", b.title);
  }
  function pickNode(id) {
    if (!ids.has(id) || panel.inert) return;
    expand(false);
    const v = s.view;
    if (v.finding) {
      if (id === v.actor) return;
      search.value = "";
      s.view = { ...serviceView(v.actor), destination: id };
      paint();
      if (matchMedia("(max-width:800px)").matches) page.scrollIntoView({ block: "start" });
      return;
    }
    const next = serviceView(id);
    if (!v.depth && !v.destination) next.camera = { ...v.camera };
    if (v.actor === id && kind(v) === "node") {
      search.value = "";
      paint(true);
      return;
    }
    push(next);
  }
  function pickEdge(e) {
    if (!e || panel.inert) return;
    expand(false);
    const base = s.view;
    const focused = base.depth || base.destination;
    push({
      ...base,
      finding: false,
      actor: focused ? base.actor : e.source,
      edge: keyFor(e),
      tab: null,
      scroll: 0,
      camera: { ...base.camera },
    });
  }
  function showRows() {
    const { rows, ...opts } = currentRows;
    grid.innerHTML = render(30, {
      ...opts,
      rows: rows.slice(0, rowsShown),
      more: rows.length > rowsShown ? "Show more · " + num(rows.length - rowsShown) + " left" : "",
    });
    const scroller = $(".net-scroll");
    scroller.scrollTop = s.view.scroll || 0;
    scroller.onscroll = () => {
      s.view.scroll = scroller.scrollTop;
    };
  }
  function list(action, label, qty, metric, rows, empty = "No matches") {
    currentRows = { action, label, qty, metric, rows, empty };
    rowsShown = Math.max(cap, s.view.limit || 0);
    showRows();
  }
  function filterNames() {
    const term = search.value.toLowerCase().trim();
    const v = s.view;
    const match = serviceSearch(term);
    const scores = new Map();
    const rows = [...index.values()].filter((n) => {
      if (v.finding && n.id === v.actor) return false;
      if (!term) return true;
      const rank = match(n.id);
      scores.set(n.id, rank);
      return rank;
    });
    if (tracks && events.length && v.tab === "live" && !v.finding && !term && layer === "all") {
      answers = [];
      const entries = events.map((event, j) => {
        const { actor: a, edge: e } = event;
        const state = recent(event, bin);
        const title = a ? a.name : e.source;
        const priority = e ? 1 : a.queue.some(Boolean) ? 0 : a.workerFull.some(Boolean) ? 2 : 3;
        return {
          state,
          priority,
          entry: item(
            String(j),
            roleName(title),
            clock(state.at * tracks.width),
            state.label,
            a ? cityName(title) : linkNote(e),
            state.active,
            title,
          ),
        };
      });
      entries.sort(
        (a, b) =>
          Number(b.state.active) - Number(a.state.active) ||
          a.priority - b.priority ||
          a.state.at - b.state.at,
      );
      list(
        "pressure",
        "Service / pool",
        "Onset",
        "Now",
        entries.map((r) => r.entry),
      );
      return;
    }
    if (tracks && v.tab === "live" && !v.finding && !term && layer === "pools") {
      const pools = [...tracks.edges].sort(
        (a, b) => b.full[bin] - a.full[bin] || b.waiting[bin] - a.waiting[bin] || b.busy[bin] - a.busy[bin],
      );
      answers = [];
      list(
        "edge",
        "Caller → callee",
        "Grants",
        "Peak / cap",
        pools.map((e) =>
          item(
            keyFor(e),
            roleName(e.source),
            num(e.grants[bin]),
            num(e.busy[bin]) + " / " + num(e.limit),
            linkNote(e),
            e.full[bin] > 0,
          ),
        ),
        "No pools configured",
      );
      return;
    }
    const order = ["in", "out", "slow", "failed"].includes(v.tab) ? v.tab : "volume";
    const score = (n) =>
      ({ in: n.in.length, out: n.out.length, slow: n.slow, failed: n.failed })[order] ??
      (observed ? n.calls : new Set([...n.in, ...n.out]).size);
    const priority = (n) => scores.get(n.id) ?? 0;
    rows.sort((a, b) => priority(b) - priority(a) || score(b) - score(a) || a.id.localeCompare(b.id));
    answers = rows;
    if (tracks && v.tab === "live" && !v.finding) {
      const score = (n) => livePair(n.id);
      const first = layer === "queue" ? 0 : 1;
      rows.sort(
        (a, b) =>
          priority(b) - priority(a) ||
          score(b)[first] - score(a)[first] ||
          score(b)[1 - first] - score(a)[1 - first] ||
          a.id.localeCompare(b.id),
      );
      list(
        "node",
        "Service",
        layer === "queue" ? "Queued" : "Outcomes",
        "Failed",
        rows.map((n) => {
          const [left, right] = score(n);
          return item(n.id, roleName(n.id), num(left), num(right), cityName(n.id), right > 0, n.id);
        }),
      );
      return;
    }
    const max = rows.reduce((m, r) => Math.max(m, score(r)), 1);
    const on = v.tab === "slow" || v.tab === "failed";
    const col = on ? (observed ? "≥100 ms" : "Failed") : v.tab === "out" ? "Callees" : "Callers";
    list(
      "node",
      v.finding ? "Destination" : "Service",
      observed ? "Calls" : "Links",
      col,
      rows.map((n) =>
        item(
          n.id,
          roleName(n.id),
          num(observed ? n.calls : new Set([...n.in, ...n.out]).size),
          num(on ? score(n) : v.tab === "out" ? n.out.length : n.in.length),
          cityName(n.id),
          on && score(n) > 0,
          n.id,
          Math.round((100 * score(n)) / max),
        ),
      ),
    );
  }
  function renderPanel(params) {
    panel.dataset.actor = params.actor || "";
    const { actor, target, view } = params;
    const sameCity = view === "node" || (target && cityName(actor) === cityName(target));
    panel.innerHTML = render(29, {
      observed,
      ...params,
      city: sameCity ? cityName(actor) : "",
      actor_label: sameCity ? roleName(actor) : serviceName(actor),
      target_label: sameCity ? roleName(target) : serviceName(target),
    });
    grid = $("#net-grid");
  }
  function showIndex() {
    const v = s.view;
    if (tracks && !v.finding) v.tab ??= "live";
    const sortBy = [
      ...(tracks && !v.finding
        ? [row("live", layer === "all" && events.length && !search.value ? "Pressure" : "Interval")]
        : []),
      row("volume", observed ? "Calls" : "Links"),
      row("in", "Callers"),
      row("out", "Callees"),
      observed ? row("slow", "≥100 ms") : row("failed", "Failures"),
    ];
    renderPanel({
      view: v.finding ? "find" : "index",
      title: v.finding
        ? "Path from " + serviceName(v.actor)
        : events.length && layer === "all" && v.tab === "live" && !search.value
          ? "Pressure timeline"
          : layer === "pools" && v.tab === "live" && !search.value
            ? "Pools"
            : "Services",
      actor: v.actor,
      target: "",
      note: v.finding
        ? "Choose a destination or click it on the map."
        : observed
          ? "Alibaba 2022 · " +
            key +
            "\n" +
            num(sum(edges, "calls")) +
            " calls" +
            (filtered ? " in visible links" : " in " + num(meta.traces) + " sampled traces")
          : events.length && layer === "all" && v.tab === "live" && !search.value
            ? "Select a row to inspect the onset of a full resource, a queue or a failure."
            : v.tab === "live" && !v.finding
              ? "Selected interval · " +
                (layer === "pools"
                  ? "by time at capacity"
                  : layer === "queue"
                    ? "by peak queue"
                    : "by failed operations")
              : (cities.size
                  ? num(cities.size) + (cities.size === 1 ? " city" : " cities")
                  : count(layout.groups.length, "group")) +
                " · " +
                count(graph.nodes.length, "service") +
                " in the recording",
      stats: [],
      tabs: sortBy,
      active: v.tab || "volume",
      actions: false,
      reverse: false,
      back: v.finding ? serviceName(v.actor) : search.value ? "Clear search" : "",
    });
    filterNames();
  }
  function showNeighbors(n) {
    const v = s.view;
    const tabs = [];
    if (n.out.length && v.dir !== "in") tabs.push(row("out", count(n.out.length, "callee")));
    if (n.in.length && v.dir !== "out") tabs.push(row("in", count(n.in.length, "caller")));
    if (!observed) tabs.push(row("routes", "Operations"));
    const tab = tabs.some((t) => t.id === v.tab) ? v.tab : tabs[0]?.id || "";
    const config = configs.get(n.id);
    const stats = observed
      ? [
          row("", "Calls", "", num(n.calls)),
          row("", "≥100 ms", "", num(n.slow), n.slow > 0),
          row("", "Peers", "", num(distinctPeers(n))),
        ]
      : [
          row("", "Replicas", "", num(config.replicas)),
          row("", "Workers", "", num(config.workers)),
          row("", "Failed · run", "", num(n.failed), n.failed > 0),
        ];
    renderPanel({
      view: "node",
      title: roleName(n.id),
      actor: n.id,
      target: "",
      note: changed || (!observed ? config.kind + " · " + count(config.routes.length, "operation") : ""),
      back: label(s.stack.at(-1) ?? emptyView()),
      stats,
      tabs,
      active: tab,
      actions: !!config,
      reverse: false,
    });
    $("#net-depth").value = v.depth;
    $("#net-dir").value = v.dir;
    $("#net-dir").title = v.depth ? "Choose link direction" : "Choose a direction to isolate neighbors";
    $("#net-depth").onchange = $("#net-dir").onchange = (event) => {
      v.depth = Number($("#net-depth").value) || (event.target.id === "net-dir" ? 1 : 0);
      v.dir = v.depth ? $("#net-dir").value : "both";
      v.tab = null;
      v.scroll = 0;
      v.camera = {};
      paint();
    };
    if (tab === "routes") {
      list(
        "operation",
        "Operation",
        "Run attempts",
        "Failed",
        config.routes.map((r) => {
          const entry = contents.report.routes[r];
          return item(
            r,
            operationName(r),
            num(entry?.attempts),
            num(entry?.failures),
            operationNote(entry, num),
            entry?.failures > 0,
          );
        }),
      );
      return;
    }
    const peers = tab ? n[tab].slice().sort(ranked) : [];
    const peak = value(peers[0] ?? { calls: 1 }) || 1;
    list(
      "edge",
      tab === "in" ? "Caller" : "Callee",
      observed ? "Calls" : tracks ? "Grants" : "Steps",
      observed ? "p99" : tracks ? "Peak / cap" : "Timeout",
      peers.map((e) => {
        const id = tab === "in" ? e.source : e.target;
        const time = observed ? num(e.p99) : e.config.map((c) => num(c.timeout_ms)).join("/");
        return item(
          keyFor(e),
          peerLabel(id, n.id),
          num(grants(e)),
          time + " ms",
          e.slow ? count(e.slow, "slow call") : "",
          e.p99 >= 100,
          id,
          tracks ? 0 : Math.round((value(e) / peak) * 100),
        );
      }),
      filtered ? "No links meet the filters." : "No direct links.",
    );
  }
  function distinctPeers(n) {
    return new Set([...n.in.map((e) => e.source), ...n.out.map((e) => e.target)]).size;
  }
  let matched, pathJob;
  async function showPath(v, route, version) {
    const params = { source: v.actor, target: v.destination, ...interval(), minimum: s.min, slow: s.slow };
    const possible = route.count
      ? (Number.isSafeInteger(route.count) ? count(route.count, "shortest path") : "Many shortest paths") +
        " · " +
        count(route.hops, "hop")
      : "No directed path" + (filtered ? " with these filters." : " in this graph.");
    const top = {
      view: "path",
      title: "",
      actor: v.actor,
      target: v.destination,
      back: serviceName(v.actor),
      stats: [],
      tabs: [],
      active: "",
      actions: false,
      reverse: true,
    };
    if (observed && route.count) {
      const key = JSON.stringify(params);
      if (pathJob?.key !== key) {
        pathJob = {
          key,
          promise: query("witnesses", params).catch((error) => {
            if (pathJob?.key === key) pathJob = null;
            throw error;
          }),
        };
      }
      renderPanel({ ...top, note: possible + "\nChecking recorded parent links…" });
      const result = await pathJob.promise;
      if (!valid() || version !== stamp) return;
      if (result.hops !== route.hops) throw Error("Path depth disagrees with the sampled graph.");
      matched = result.paths;
      const selection = matched.find((p) => p.nodes.join(" → ") === v.chain);
      const traces = new Set(matched.flatMap((p) => p.traces.map((t) => t.id)));
      const tab = v.tab || "links";
      if (selection) {
        renderPanel({
          ...top,
          back: "Recorded paths",
          reverse: false,
          note:
            selection.nodes.join(" → ") +
            "\n" +
            count(selection.traces.length, "trace") +
            " with matching parents",
        });
        list(
          "chain-trace",
          "Trace",
          "",
          "Hops",
          selection.traces.map((t) => item(t.id, t.id, "", t.spans.length)),
        );
        map.highlight(selection.nodes);
        return;
      }
      const summary = matched.length
        ? num(matched.length) + " found end to end in " + count(traces.size, "trace")
        : "No complete chain in a single trace.";
      renderPanel({
        ...top,
        note: possible + "\n" + summary,
        tabs: [row("links", "All links"), row("recorded", "Recorded paths · " + num(matched.length))],
        active: tab,
      });
      if (tab === "recorded") {
        list(
          "chain",
          "Via",
          "Hops",
          "Traces",
          matched.map((p, i) => {
            const middle = p.nodes.slice(1, -1);
            return item(
              String(i),
              middle[0] || "Direct",
              route.hops,
              num(p.traces.length),
              middle.slice(1).join(" → "),
              false,
              middle[0],
            );
          }),
          "The connections exist separately. No trace links them in order.",
        );
        return;
      }
    } else {
      renderPanel({
        ...top,
        note: possible + (route.count ? "\nConfigured connections can belong to different journeys." : ""),
      });
    }
    list(
      "edge",
      "Directed link",
      observed ? "Calls" : tracks ? "Grants" : "Steps",
      observed ? "p99" : tracks ? "Peak / cap" : "Protocol",
      [...route.edges].map((e) =>
        item(
          keyFor(e),
          roleName(e.source),
          num(value(e)),
          observed ? num(e.p99) + " ms" : e.config[0].protocol,
          linkNote(e),
          e.p99 >= 100,
          e.source,
        ),
      ),
      "Try reversing direction.",
    );
  }
  async function showEdge(e, version) {
    const v = s.view;
    const opts = {
      view: "edge",
      title: "",
      actor: e.source,
      target: e.target,
      back: label(s.stack.at(-1) ?? emptyView()),
      actions: false,
      reverse: lookup.has(pairId(e.target, e.source)) && e.source !== e.target,
    };
    if (!observed) {
      const clients = e.config;
      const fields = (key) => clients.map(key).join(" / ");
      renderPanel({
        ...opts,
        stats: [
          row(
            "",
            "Pool size",
            "",
            fields((c) => num(c.pool?.size)),
          ),
          row(
            "",
            "Timeout",
            "",
            fields((c) => num(c.timeout_ms) + " ms"),
          ),
          row(
            "",
            "Max attempts",
            "",
            fields((c) => num(c.max_attempts)),
          ),
        ],
        note: fields((c) => c.protocol + " · " + c.balance.replaceAll("_", " ")),
        actions: true,
        tabs: [],
        active: "",
      });
      list(
        "operation",
        "Caller operation",
        "Count",
        "Chance",
        clients.flatMap((c) =>
          c.calls.map((step) =>
            item(
              step.source_route,
              operationName(step.source_route),
              step.count,
              num(step.probability_ppm / 10000) + "%",
              "→ " + (cityName(e.target) ? operationName(step.target_route) : step.target_route),
            ),
          ),
        ),
        "This connection has no call steps.",
      );
      return;
    }
    const stats = [
      row("", "Calls", "", num(e.calls)),
      row("", "≥100 ms", "", num(e.slow), !!e.slow),
      row("", "p99", "", num(e.p99) + " ms"),
    ];
    const note =
      Object.entries(e.modes)
        .map(([m, c]) => m + " " + num(c))
        .join(" · ") +
      "   ·   " +
      span();
    const tab = v.tab || "traces";
    renderPanel({ ...opts, note, stats, tabs: [], active: "" });
    const d = await query("link", { source: e.source, target: e.target, ...interval() });
    if (!valid() || version !== stamp) return;
    const tabs = [
      row("traces", count(d.traces.length, "trace")),
      row("interfaces", count(d.interfaces.length, "interface")),
    ];
    const slow = d.traces.filter((r) => r.slow).length;
    renderPanel({
      ...opts,
      note: note + (slow ? "\n" + count(e.slow, "slow call") + " in " + count(slow, "trace") : ""),
      stats,
      tabs,
      active: tab,
    });
    if (tab === "interfaces")
      list(
        "",
        "Interface",
        "Calls",
        "p99",
        d.interfaces.map((i) => item("", i.name, num(i.count), num(i.p99) + " ms", i.mode, i.p99 >= 100)),
      );
    else
      list(
        "open-trace",
        "Trace",
        "Calls",
        "Max",
        d.traces.map((t) => item(t.id, t.id, num(t.count), num(t.max) + " ms", "", t.slow > 0)),
      );
  }
  async function trace(id, chain) {
    const version = ++stamp,
      edge = lookup.get(s.view.edge) ?? { source: s.view.actor, target: s.view.destination, chain };
    const [record, { mountSpans }] = await Promise.all([query("spans", { trace: id }), import("./spans.js")]);
    if (!valid() || version !== stamp) return;
    stop();
    page.className = "system";
    page.innerHTML = render(22, { ...record, focus: edge.source });

    mountSpans(page, s.view.edge || chain ? { ...edge, ...interval() } : null);
  }

  function paint(center = false) {
    if (!index || !valid()) return;
    const version = ++stamp;
    let v = s.view;
    if (v.edge && v.destination && !lookup.has(v.edge)) {
      s.stack = [];
      s.view = { ...serviceView(v.actor), destination: v.destination };
      return paint();
    }
    if (v.edge && !lookup.has(v.edge)) {
      const [a, b] = JSON.parse(v.edge);
      changed = observed
        ? "No calls from " + a + " to " + b + " in the visible links."
        : "No configured connection from " + a + " to " + b + ".";
      s.stack = [];
      v = s.view = serviceView(ids.has(a) ? a : "");
    }
    const e = lookup.get(v.edge);
    let n = index.get(v.actor);
    if (!n && v.actor) {
      s.stack = [];
      s.view = emptyView();
      return paint();
    }
    const route = v.destination ? corridors(edges, v.actor, v.destination) : null;
    const local = n ? neighborhood(edges, n.id, v.depth || 1, v.dir) : null;
    const group = route?.count ? route : v.depth ? local : null;
    if (v.edge && group && !group.edges.has(e)) {
      s.view = { ...serviceView(e.source), edge: v.edge };
      return paint();
    }
    const visibleEdges = group ? [...group.edges] : edges;
    const visibleNodes = group
      ? [
          ...indexLinks(
            [...group.nodes].map((id) => index.get(id)),
            visibleEdges,
          ).values(),
        ]
      : [...index.values()];
    if (v.depth && n) n = visibleNodes.find((p) => p.id === n.id);
    fan = v.depth === 1 && n && visibleEdges.length ? { node: n, dir: v.dir, selected: v.edge || "" } : null;
    page.classList.toggle("one-hop", !!fan);
    rail.classList.remove("lit");
    if (fan) drawFan();
    else rail.replaceChildren();
    if (route?.count) {
      const xy = new Map(layered(v.actor, visibleEdges).map((n) => [n.id, n]));
      for (const node of visibleNodes) Object.assign(node, xy.get(node.id));
    }
    // A separate copy protects the system coordinates from a path layout.
    if (!fan)
      map.show(
        {
          nodes: visibleNodes,
          edges: visibleEdges,
          observed,
          actor: n?.id,
          edge: e,
          active: local?.edges,
          path: !!route?.count,
          destination: v.destination,
          filtered,
        },
        v.camera,
        center ? n?.id : null,
      );
    visibleGroup = group?.nodes;
    const limited = filtered || !!group;
    $("#net-count").textContent =
      (limited ? num(group ? group.nodes.size : distinct(visibleEdges).size) + " / " : "") +
      count(nodes.length, "service") +
      "   ·   " +
      (limited ? num(visibleEdges.length) + " / " : "") +
      count(full.length, "link");
    $("#net-key").textContent = fan
      ? observed
        ? "Width by calls"
        : tracks
          ? "Width by lease grants"
          : "Loading grants…"
      : e
        ? "Caller → callee"
        : route?.count
          ? "Shortest directed paths"
          : n
            ? tracks
              ? legend()
              : "Teal in  ·  Indigo out"
            : observed
              ? "Size by calls  ·  Color by group"
              : tracks
                ? legend()
                : "Size by links";
    $("#net-reset").hidden = !filtered;
    const searching = !!search.value.trim();
    answers = null;
    const label = v.finding ? "Destination service" : "Find a service";
    search.placeholder = label;
    search.setAttribute("aria-label", label);
    if (searching || v.finding || !n) showIndex();
    else if (e) showEdge(e, version);
    else if (route) showPath(v, route, version);
    else {
      showNeighbors(n);
      serviceEvidence({
        id: n.id,
        observed,
        study,
        dialog,
        panel,
        query,
        row,
        num,
        trace,
        replay,
        run,
        contents,
        range: interval(),
        valid: () => valid() && stamp === version,
      });
    }
    dock?.sync(n?.id || "", search.value, visibleGroup, s.from, s.to);
    if (tracks) showFrame(bin, playing, false);
    sync(n?.id || "");
    changed = "";
  }
  function apply() {
    edges = observed ? scopeLinks(total, s.min, s.slow) : total;
    lookup = new Map(edges.map((e) => [keyFor(e), e]));
    filtered = observed && (!all() || s.slow || s.min > 1);
    index = indexLinks(nodes, edges);
    if (observed) {
      $("#net-min").value = s.min;
      $("#net-slow").setAttribute("aria-pressed", String(s.slow));
      showWindow();
    }
    paint();
  }
  async function refresh() {
    const request = ++started;
    stamp++;
    panel.inert = true;
    let result;
    try {
      result = observed && !all() ? (await query("network", interval())).edges : full;
    } catch (error) {
      if (!valid() || request !== started) return;
      s.from = 0;
      s.to = meta.duration;
      shared.sample.pin = null;
      total = full;
      apply();
      throw error;
    } finally {
      if (valid() && request === started) panel.inert = false;
    }
    if (!valid() || request !== started) return;
    total = result;
    apply();
  }
  function showWindow() {
    const b = $("#net-brush"),
      mark = $("#net-brush i");
    b.setAttribute("aria-valuenow", s.from / 1000);
    b.setAttribute("aria-valuetext", span());
    $("#net-window").textContent = span() + (all() ? "" : " ×");
    mark.hidden = all();
    mark.style.left = (100 * s.from) / meta.duration + "%";
    mark.style.width = (100 * (s.to - s.from)) / meta.duration + "%";
  }
  function selectWindow(a, b) {
    s.from = Math.min(a, b) * meta.width;
    s.to = (Math.max(a, b) + 1) * meta.width;
    shared.sample.width = meta.width;
    shared.sample.pin = a === b ? a : null;
    shared.sample.saved = null;
    if (s.view.destination) s.view.camera = {};
    return refresh();
  }
  function brush() {
    const b = $("#net-brush"),
      last = meta.bins.length - 1,
      output = $("#net-brush output");
    let start;
    const pos = (e) =>
      Math.min(
        last,
        Math.max(
          0,
          Math.floor((meta.bins.length * (e.clientX - b.getBoundingClientRect().left)) / b.clientWidth),
        ),
      );
    function move(e) {
      const i = pos(e);
      output.textContent = seconds(i * meta.width) + " · " + count(meta.bins[i], "call");
      output.hidden = false;
      output.style.left =
        Math.max(80, Math.min(b.clientWidth - 80, (b.clientWidth * (i + 0.5)) / meta.bins.length)) + "px";
      if (start != null) {
        const mark = $("#net-brush i");
        mark.hidden = false;
        mark.style.left = (100 * Math.min(i, start)) / meta.bins.length + "%";
        mark.style.width = (100 * (Math.abs(i - start) + 1)) / meta.bins.length + "%";
      }
    }
    b.onpointerdown = (e) => {
      start = pos(e);
      b.setPointerCapture(e.pointerId);
      move(e);
    };
    b.onpointermove = move;
    b.onpointerleave = () => {
      output.hidden = true;
    };
    b.onpointerup = (e) => {
      if (start == null) return;
      const i = pos(e);
      selectWindow(start, i);
      start = null;
      output.hidden = true;
    };
    b.onpointercancel = () => {
      start = null;
      output.hidden = true;
      showWindow();
    };
    b.onkeydown = (e) => {
      let i = all() ? -1 : s.from / meta.width;
      if (e.key === "ArrowLeft") i = Math.max(0, i - 1);
      else if (e.key === "ArrowRight") i = Math.min(last, i + 1);
      else if (e.key === "Home") i = 0;
      else if (e.key === "End") i = last;
      else return;
      e.preventDefault();
      selectWindow(i, i);
    };
    $("#net-window").onclick = () => selectWindow(0, last);
    $("#net-min").onchange = (e) => {
      s.min = Math.min(1000000000, Math.max(1, Math.floor(Number(e.target.value) || 1)));
      apply();
    };
    $("#net-slow").onclick = () => {
      s.slow = !s.slow;
      apply();
    };
    $("#net-reset").onclick = () => {
      s.slow = false;
      s.min = 1;
      selectWindow(0, last);
    };
  }
  function help() {
    dialog.className = "";
    dialog.innerHTML = render(5, {
      title: "Reading the graph",
      intro: observed
        ? "Each arrow points from caller to callee. Size reflects incident calls. A red dot marks a service on a call lasting at least 100 ms."
        : "Arrows show configured client connections. Size reflects link count. On Traffic and Failures, red marks services with failed operations in the selected interval.",
      sections: [
        {
          title: "Controls",
          action: "",
          rows: [
            row(
              "",
              "Clusters",
              count(layout.groups.length, "group") +
                " inferred from shared connections. Color repeats across the map. Groups do not represent ownership.",
            ),
            row(
              "",
              "Inspect",
              "Select a service or link on the map or in the index. Use 1 or 2 hops to isolate its dependencies.",
            ),
            row(
              "",
              "Navigate",
              "Drag to pan. Scroll or pinch to zoom. Click the percentage to fit. Press / to search and Esc to go back.",
            ),
            ...(observed
              ? [
                  row(
                    "",
                    "Time and filters",
                    "Drag across the strip to select call start times. ≥100 ms keeps whole links with a slow call. p99 is calculated over all calls on a link within the interval.",
                  ),
                ]
              : [
                  row(
                    "",
                    "Playback",
                    "Space plays or pauses. Drag across the four tracks or step with ← and →. Each track has its own scale. Select a service row to follow it. Row order holds during play and updates on pause.",
                  ),
                  row(
                    "",
                    "Measurements",
                    "Blue dashes show the direction of recorded lease grants. Purple links reached capacity. Amber squares mark pool waiters, amber rings show queued work and red marks failed operations. Gauges show the highest replica peak within the interval. Requests count arrivals and failures count completions, which can occur later.",
                  ),
                  row(
                    "",
                    "Scope",
                    "The timeline covers the entire system. Intervals include their start and exclude their end. Linked failures can belong to one request. Open a trace for causality when available.",
                  ),
                  row(
                    "",
                    "Model",
                    "A connection can have several call steps. Steps describe the configuration. Open an operation to see its recorded telemetry.",
                  ),
                ]),
          ],
        },
      ],
    });
    dialog.showModal();
  }
  function keyDown(e) {
    if (!valid() || dialog.open || e.defaultPrevented || !document.querySelector(".lab")?.hidden) return;
    if (investigation?.key(e)) return;
    if (dock?.toggle && !e.target.matches("input,textarea,select,button,[contenteditable=true]")) {
      if (e.key === " ") {
        e.preventDefault();
        return dock.toggle();
      }
      if (["ArrowLeft", "ArrowRight"].includes(e.key)) {
        e.preventDefault();
        return dock.step(e.key === "ArrowLeft" ? -1 : 1);
      }
    }
    if (e.key === "Escape") {
      if (page.classList.contains("expanded")) expand(false);
      else if (search.value) {
        search.value = "";
        paint();
      } else if (s.view.actor) previous();
      else if (filtered) $("#net-reset").click();
      e.preventDefault();
    } else if (e.key === "/" && !e.target.matches("input,textarea,select")) {
      e.preventDefault();
      expand(false);
      search.select();
    }
  }
  document.addEventListener("keydown", keyDown);
  search.oninput = () => {
    s.view.scroll = 0;
    paint();
  };
  search.onkeydown = (e) => {
    if (e.key === "Enter" && answers?.length) {
      e.preventDefault();
      pickNode(answers[0].id);
      search.blur();
    }
  };
  page.onclick = (e) => {
    if (investigation?.click(e)) return;
    const b = e.target.closest("button,.branch");
    if (!b || !index) return;
    const d = b.dataset,
      v = s.view;
    if (d.pressure) {
      const event = events[+d.pressure];
      dock.seek(recent(event, bin).at);
      if (event.actor) return pickNode(event.actor.name);
      return pickEdge(lookup.get(keyFor(event.edge)));
    }
    if (d.layer) return highlight(d.layer === layer ? "all" : d.layer);
    if (d.node) return pickNode(d.node);
    if (d.edge) return pickEdge(lookup.get(d.edge));
    if (d.openTrace) return trace(d.openTrace);
    if (d.chain != null) {
      const path = matched[+d.chain];
      push({ ...v, chain: path.nodes.join(" → "), camera: { ...v.camera }, scroll: 0 });
      return;
    }
    if (d.chainTrace) {
      const path = matched.find((p) => p.nodes.join(" → ") === v.chain);
      return trace(d.chainTrace, path.traces.find((t) => t.id === d.chainTrace).spans);
    }
    if (d.operation) return telemetry(d.operation);
    if (d.tab) {
      if (search.value.trim() && !v.finding) {
        const term = search.value;
        resetIndex();
        search.value = term;
      }
      s.view.tab = d.tab;
      s.view.scroll = 0;
      paint();
      return;
    }
    if (d.mode) {
      if (observed === (d.mode === "sample")) return;
      shared.observed = !observed;
      v.camera = {};
      v.tab = null;
      s.stack = [];
      return back();
    }
    switch (b.id) {
      case "net-home":
        return resetIndex();
      case "net-help":
        return help();
      case "net-full":
        return expand(!page.classList.contains("expanded"));
      case "net-back":
        if (search.value && !v.finding) {
          search.value = "";
          return paint();
        }
        return previous();
      case "net-next": {
        const scroll = $(".net-scroll").scrollTop;
        s.view.limit = rowsShown += cap;
        showRows();
        if (tracks && ["edge", "pressure"].includes(currentRows.action)) updateRows();
        $(".net-scroll").scrollTop = scroll;
        return;
      }
      case "net-path":
        push({ ...serviceView(v.actor), finding: true });
        search.focus();
        return;
      case "net-reverse":
        if (v.edge) {
          const e = lookup.get(v.edge);
          push({ ...serviceView(e.target), edge: pairId(e.target, e.source) });
          return;
        }
        s.view = { ...serviceView(v.destination), destination: v.actor };
        return paint();
      case "method":
        dock?.pause?.();
        return method(dialog, render, contents, run);
      case "net-metrics":
        return telemetry(configs.get(panel.dataset.actor).routes[0]);
      case "net-capacity":
        return replay(panel.dataset.actor, Math.floor(shared.run.at || 0));
    }
  };
  if (observed) brush();
  await refresh();
  if (!valid()) return;
  try {
    const data = observed
      ? meta
      : await remember("motion/" + run.id, () => query("motion").then(indexMotion));
    if (!valid()) return;
    if (!observed) {
      tracks = data;
      events = pressure(data);
    }
    dock = activity({
      page,
      render,
      num,
      source: observed ? shared.sample : shared.run,
      data,
      observed,
      events: run.meta.mode !== "metrics",
      update: showFrame,
      pick: pickNode,
      selectWindow,
      peers: (id) => distinctPeers(index.get(id)),
    });
    if (!observed)
      investigation = investigate({
        page,
        contents,
        render,
        query,
        num,
        dock,
        tracks,
        inspect,
        replay,
        dismiss,
        map,
        valid,
        current: () => ({ bin, service: s.view.actor, layer }),
        model: () => ({ nodes: [...index.values()], edges, observed: false }),
        expand,
      });
    paint();
    if (pendingEvent) investigation?.fromState(pendingEvent);
  } catch (error) {
    if (!valid()) return;
    $("#rack").textContent = "Playback unavailable. " + error.message;
    throw error;
  }
}
