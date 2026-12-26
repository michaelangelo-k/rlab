// Route identity and call-step identity are different. A shared destination
// appears once in a route list but can have many independent paths to it.
const add = (map, key, value) => {
  if (!map.has(key)) map.set(key, []);
  map.get(key).push(value);
};
const fmt = (n) => n.toLocaleString("en-US");
const pageSize = 32;

export function network({ graph, report }) {
  const sources = new Map(),
    targets = new Map(),
    streams = new Map();
  const active = (row) => !report.scenario || row.scenario === report.scenario;
  for (const w of graph.workload) if (active(w)) add(streams, w.route, w);
  for (const edge of graph.edges) {
    for (const c of edge.calls) {
      if (!active(c) || c.probability_ppm === 0) continue;
      const link = { source: c.source_route, target: c.target_route, edge, c };
      add(sources, link.target, link);
      add(targets, link.source, link);
    }
  }
  for (const links of targets.values()) links.sort((a, b) => a.c.step - b.c.step);
  return { sources, targets, streams, totals: report.routes };
}

function distances(map, root, direction) {
  const queue = [root],
    dist = new Map([[root, 0]]);
  for (const r of queue) {
    for (const link of map.get(r) || []) {
      const next = link[direction];
      if (dist.has(next)) continue;
      dist.set(next, dist.get(r) + 1);
      queue.push(next);
    }
  }
  return dist;
}

// Count suffixes in reverse topological order, then walk only the requested
// path. Rejoining branches can have exponentially many paths in a small DAG.
function path(net, start, end, direct, index) {
  const rank = BigInt(index);
  if (start === end) return { links: [], paths: "1 of 1 · entry", multiple: false };
  if (direct) {
    const choices = net.targets.get(start).filter((x) => x.target === end);
    const i = Number(((rank % BigInt(choices.length)) + BigInt(choices.length)) % BigInt(choices.length));
    return {
      links: [choices[i]],
      paths: i + 1 + " of " + choices.length,
      multiple: choices.length > 1,
    };
  }
  const toEnd = distances(net.sources, end, "source");
  const outgoing = new Map(),
    incoming = new Map(),
    queue = new Set([start]);
  for (const from of queue) {
    const choices = (net.targets.get(from) || []).filter((x) => toEnd.has(x.target));
    outgoing.set(from, choices);
    for (const link of choices) {
      add(incoming, link.target, link);
      queue.add(link.target);
    }
  }
  const ready = [end],
    paths = new Map([[end, 1n]]),
    pending = new Map();
  for (const [route, choices] of outgoing) pending.set(route, choices.length);
  for (const route of ready) {
    for (const { source } of incoming.get(route) || []) {
      paths.set(source, (paths.get(source) || 0n) + paths.get(route));
      pending.set(source, pending.get(source) - 1);
      if (pending.get(source) === 0) ready.push(source);
    }
  }
  const links = [];
  if (ready.length !== queue.size || outgoing.get(end).length) {
    // Invalid drafts can have cycles. Distances strictly decrease on this path.
    while (start !== end) {
      const next = outgoing.get(start).find((x) => toEnd.get(x.target) < toEnd.get(start));
      links.push(next);
      start = next.target;
    }
    return { links, paths: "Shortest only · cycle", multiple: false };
  }
  const total = paths.get(start),
    ordinal = ((rank % total) + total) % total;
  let skip = ordinal;
  while (start !== end) {
    for (const link of outgoing.get(start)) {
      if (skip < paths.get(link.target)) {
        links.push(link);
        start = link.target;
        break;
      }
      skip -= paths.get(link.target);
    }
  }
  return { links, paths: fmt(ordinal + 1n) + " of " + fmt(total), multiple: total > 1n };
}

function constraints({ edge, c }) {
  const protocol = { http1: "HTTP/1", postgres_simple: "Postgres" }[edge.protocol] ?? edge.protocol;
  const parts = ["Step " + (c.step + 1) + " ×" + c.count];
  if (c.after_steps.length)
    parts.push(
      "after step" + (c.after_steps.length > 1 ? "s " : " ") + c.after_steps.map((i) => i + 1).join(", "),
    );
  if (c.probability_ppm < 1000000) parts.push(c.probability_ppm / 10000 + "% each");
  parts.push(protocol + " · " + fmt(edge.timeout_ms) + " ms");
  if (edge.max_attempts > 1) parts.push("up to " + fmt(edge.max_attempts) + " attempts");
  return parts.join(" · ");
}

function ingress(streams) {
  if (!streams) return "Caller";
  if (streams.length > 1) return fmt(streams.length) + " streams";
  const [s] = streams;
  const rate = s.min_rps === s.max_rps ? fmt(s.min_rps) : fmt(s.min_rps) + "–" + fmt(s.max_rps);
  return rate + " req/s · " + (s.deadline_ms == null ? "no deadline" : fmt(s.deadline_ms) + " ms deadline");
}

export function impactView(net, route, state = {}) {
  const up = distances(net.sources, route, "source");
  const down = distances(net.targets, route, "target");
  const entries = [...net.streams.keys()].filter((name) => up.has(name));
  const upstream = [...up.keys()].slice(1),
    downstream = [...down.keys()].slice(1);
  const modes = {
    entries: ["Entries", entries],
    callers: ["Direct callers", upstream.filter((r) => up.get(r) === 1)],
    up: ["Upstream", upstream],
    calls: ["Direct targets", downstream.filter((r) => down.get(r) === 1)],
    down: ["Downstream", downstream],
  };
  const mode =
    state.mode ||
    (entries.some((r) => r !== route)
      ? "entries"
      : downstream.length
        ? "down"
        : upstream.length
          ? "up"
          : "entries");
  const tabs = Object.entries(modes).map(([id, [label, list]]) => ({
    id,
    label,
    count: list.length,
    current: id === mode,
  }));
  const query = state.query || "",
    search = query.trim().toLowerCase();
  const forward = mode === "down" || mode === "calls";
  const dist = forward ? down : up;
  const list = modes[mode][1].filter((r) => r.toLowerCase().includes(search));
  // Deepest dependencies first for an entry. Otherwise surface failed callers.
  list.sort(
    (a, b) =>
      (mode === "down" && dist.get(b) - dist.get(a)) ||
      (net.totals[b]?.failures || 0) - (net.totals[a]?.failures || 0) ||
      a.localeCompare(b),
  );
  const offset = state.offset || 0;
  const page = list.slice(offset, offset + pageSize);
  const pick = page.includes(state.pick) ? state.pick : page[0];
  const items = page.map((name) => ({
    name,
    selected: name === pick,
    distance: dist.get(name) === 1 ? "Direct" : dist.get(name) ? dist.get(name) + " hops" : "Entry",
  }));
  const totals = net.totals[route];
  const summary = totals
    ? fmt(totals.attempts) +
      " attempts · " +
      fmt(totals.failures) +
      " failed" +
      (totals.p99_ms == null ? "" : " · successful p99 " + fmt(totals.p99_ms) + " ms")
    : "No recorded attempts";
  const model = {
    route,
    summary,
    tabs,
    query,
    items,
    prev: offset > 0,
    next: offset + page.length < list.length,
    range: fmt(offset + 1) + "–" + fmt(offset + page.length) + " of " + fmt(list.length),
    hops: [],
    paths: "",
    multiple: false,
  };
  if (!pick) return model;
  const [start, end] = forward ? [route, pick] : [pick, route];
  const trail = path(net, start, end, mode === "callers" || mode === "calls", state.index || 0);
  model.multiple = trail.multiple;
  model.paths = trail.paths;
  function hop(name, note, more) {
    const row = net.totals[name];
    model.hops.push({
      name,
      note,
      more,
      current: name === route,
      failed: !!row?.failures,
      summary: row ? fmt(row.failures) + " / " + fmt(row.attempts) : "—",
    });
  }
  const streams = net.streams.get(start);
  hop(
    start,
    ingress(streams),
    streams
      ? streams.map((s) => ingress([s]) + " · " + s.start_ms + "–" + s.end_ms + " ms").join("\n")
      : "Upstream call",
  );
  for (const link of trail.links) {
    const { edge, c } = link;
    const details = [
      "From " + link.source,
      edge.protocol + " · " + edge.timeout_ms + " ms timeout",
      "Max attempts " + edge.max_attempts,
    ];
    if (edge.pool)
      details.push(
        "Pool " + edge.pool.size + " per replica · " + edge.pool.acquire_timeout_ms + " ms to acquire",
      );
    for (const step of c.after_steps) {
      const gate = net.targets.get(link.source).find((l) => l.c.step === step);
      if (gate) details.push("Requires step " + (step + 1) + " · " + gate.target + " ×" + gate.c.count);
    }
    hop(link.target, constraints(link), details.join("\n"));
  }
  return model;
}

export function impact({ root, render, contents, route, select }) {
  const net = network(contents);
  let state = {};
  function paint(focus, caret) {
    const model = impactView(net, route, state);
    state.mode = model.tabs.find((t) => t.current).id;
    state.pick = model.items.find((x) => x.selected)?.name;
    const old = root.querySelector(".ip-list")?.scrollTop || 0;
    const narrow = root.clientWidth <= 740;
    root.innerHTML = render(19, model);
    const pane = root.firstElementChild,
      search = pane.querySelector("input");
    if (focus === "pick" || focus?.startsWith("[data-path=")) pane.querySelector(".ip-list").scrollTop = old;
    const active =
      focus === "search"
        ? search
        : focus === "pick"
          ? pane.querySelector("[data-pick][aria-pressed=true]")
          : focus === "mode"
            ? pane.querySelector("[data-mode][aria-pressed=true]")
            : focus;
    if (active) {
      const element = typeof active === "string" ? pane.querySelector(active) : active;
      element?.focus({ preventScroll: true });
      if (caret != null) search.setSelectionRange(caret, caret);
    }
    search.oninput = () => {
      state = { mode: state.mode, query: search.value };
      paint("search", search.selectionStart);
    };
    pane.onkeydown = (e) => {
      if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      if (e.target === search && ["ArrowDown", "Enter"].includes(e.key)) {
        e.preventDefault();
        pane.querySelector("[data-pick][aria-pressed=true]")?.focus();
        return;
      }
      if (!e.target.matches("[data-pick]") || !["ArrowDown", "ArrowUp"].includes(e.key)) return;
      e.preventDefault();
      const direction = e.key === "ArrowDown" ? 1 : -1;
      const next = direction === 1 ? e.target.nextElementSibling : e.target.previousElementSibling;
      if (next) state = { ...state, pick: next.dataset.pick, index: 0 };
      else {
        if (direction === 1 ? !model.next : !model.prev) return;
        const offset = (state.offset || 0) + direction * pageSize;
        state = { ...state, index: 0, offset };
        const items = impactView(net, route, state).items;
        state.pick = direction === 1 ? items[0].name : items.at(-1).name;
      }
      paint("pick");
      root.querySelector("[data-pick][aria-pressed=true]").scrollIntoView({ block: "nearest" });
    };
    pane.querySelector("select").onchange = (e) => {
      state = { mode: e.target.value };
      paint("select");
    };
    pane.onclick = (e) => {
      const button = e.target.closest("button");
      if (!button) return;
      const { mode, pick, page, path, center } = button.dataset;
      if (center) {
        route = center;
        state = {};
        paint(narrow ? "select" : "mode");
        select(center);
      } else if (mode) {
        state = { mode };
        paint("mode");
      } else if (pick) {
        state = { ...state, pick, index: 0 };
        paint("pick");
      } else if (page) {
        state = { ...state, index: 0, offset: (state.offset || 0) + Number(page) * pageSize };
        paint("[data-pick]");
      } else if (path) {
        state.index = BigInt(state.index || 0) + BigInt(path);
        paint("[data-path='" + path + "']");
      }
    };
  }
  paint();
}
