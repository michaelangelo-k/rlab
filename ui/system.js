// The recording and the sampled call graph have separate clocks, filters and cursors.
import { cityName, roleName, serviceName, displayText } from "./display.js";

// Search and activity must agree even when the user pastes the backend ID,
// the displayed name, or enters a role before the city.
export function serviceSearch(input) {
  const term = input.trim().toLowerCase();
  if (!term) return () => 1;
  const clean = (s) => s.replace(/[·\s-]+/g, " ").trim();
  const query = clean(term),
    tokens = query.split(" ");
  return (id) => {
    const raw = id.toLowerCase();
    if (raw === term) return 4;
    if (!cityName(id) || !query) return raw.startsWith(term) ? 3 : raw.includes(term) ? 1 : 0;
    const label = clean(serviceName(id).toLowerCase());
    if (label === query) return 4;
    if (label.startsWith(query) || roleName(id).toLowerCase() === query) return 3;
    if (label.includes(query)) return 2;
    return tokens.every((t) => label.includes(t)) ? 1 : 0;
  };
}

const cache = new Map(),
  selections = new Map();
export function selectionFor(key) {
  if (!selections.has(key))
    selections.set(key, {
      observed: false,
      actor: "",
      sample: { style: "heat" },
      run: { style: "bars" },
    });
  return selections.get(key);
}
export function showResult(key) {
  const selection = selectionFor(key);
  Object.assign(selection, {
    observed: false,
    run: { style: "bars" },
  });
}
export function locate(key, name) {
  const selection = selectionFor(key);
  if (selection) Object.assign(selection, { actor: name, touched: true });
}
const ratio = (value, total) =>
  !total
    ? "—"
    : value && value / total < 0.00001
      ? "<0.001%"
      : ((100 * value) / total).toFixed(3).replace(/\.?0+$/, "") + "%";
const sum = (a) => a.reduce((x, y) => x + y, 0);
export function remember(key, fetch) {
  if (!cache.has(key)) {
    if (cache.size >= 6) cache.delete(cache.keys().next().value);
    cache.set(
      key,
      fetch().catch((e) => {
        cache.delete(key);
        throw e;
      }),
    );
  }
  return cache.get(key);
}

export function showList(dialog, title, items, choose) {
  dialog.replaceChildren();
  dialog.className = "sys-list";
  const head = document.createElement("h2");
  head.textContent = displayText(title);
  const close = document.createElement("button");
  close.textContent = "Close";
  close.onclick = () => dialog.close();
  head.append(close);
  const search = document.createElement("input");
  search.type = "search";
  search.placeholder = "Filter " + displayText(title).toLowerCase();
  search.setAttribute("aria-label", search.placeholder);
  const body = document.createElement("div");
  function paint() {
    body.replaceChildren();
    const term = search.value.toLowerCase();
    const matches = items.filter((x) => {
      const text = x.label + " " + x.note;
      return text.toLowerCase().includes(term) || displayText(text).toLowerCase().includes(term);
    });
    let start = 0;
    function appendPage() {
      const end = Math.min(start + 60, matches.length);
      for (const r of matches.slice(start, end)) {
        const b = document.createElement("button");
        b.textContent = displayText([r.label, r.note, r.value].filter(Boolean).join("  ·  "));
        b.onclick = () => {
          dialog.close();
          choose(r.id);
        };
        body.append(b);
      }
      start = end;
      if (start < matches.length) {
        const more = document.createElement("button");
        more.textContent = "Show more · " + (matches.length - start) + " left";
        more.onclick = () => {
          more.remove();
          appendPage();
        };
        body.append(more);
      }
    }
    appendPage();
    if (!body.childElementCount) body.textContent = "No matches";
  }
  dialog.append(head, search, body);
  search.oninput = paint;
  paint();
  dialog.showModal();
  search.focus();
}

export function method(dialog, render, doc, run) {
  const scene = doc.resolved.actors;
  const streams = doc.graph.workload.length;
  dialog.className = "sys-list";
  dialog.innerHTML = render(5, {
    title: "From trace to stress test",
    intro: "Alibaba · Microservices 2022 · CallGraph_0\nS_78126003 · 0–180 s · anonymized sample",
    sections: [
      { title: "Observed", action: "", rows: [] },
      { title: "Stress run", action: "", rows: [] },
    ],
  });
  // The text is about this particular public input. No telemetry leaves this browser.
  const text = [
    [
      "Observed",
      "The importer kept 67,911 distinct calls. It dropped self-calls, unresolved endpoints and conflicting IDs, then combined duplicate observations using the earliest start and longest response. Each call appears at both services. The overview counts it once.",
      "RTT includes calls sent and received. A zero is the recorded value. Trace links require matching trace, parent ID and endpoints. Gaps remain.",
    ],
    [
      "Stress run",
      "The starting model multiplies each path’s call count by 16,384, spreads arrivals across active windows and rounds to whole requests per second. It changes the timing. A model second does not correspond to a source incident.",
      "The model uses HTTP/1 operations. Relay cache calls become direct demand. Other paths use one hop with a pool. Destination work uses median response time bounded to 1–20 ms. The model omits the original protocols, tails and nested fan-out.",
      "P95 and Peak provision workers and pools from the 95th percentile or maximum active-second demand, plus one slot. Both check 99.9% availability per path over 10 seconds. These are experimental assumptions.",
      run.name +
        " · " +
        scene.length +
        " actors · " +
        streams +
        " streams. Incoming failures count each request once. Route outcomes include the work it started.",
    ],
  ];
  dialog.querySelectorAll("section").forEach((section, i) => {
    section.replaceChildren();
    for (const [j, t] of text[i].entries()) {
      const el = document.createElement(j ? "p" : "h3");
      el.textContent = t;
      section.append(el);
    }
  });
  const button = document.createElement("button");
  button.textContent = "Close";
  button.onclick = () => dialog.close();
  dialog.prepend(button);
  dialog.showModal();
}

import { bucketAt, clock, totalsAt, transport, windowText } from "./playhead.js";

export function activity({
  page,
  render,
  num,
  source,
  data,
  observed,
  events,
  update,
  pick,
  selectWindow,
  peers,
}) {
  const $ = (sel) => page.querySelector(sel),
    dock = $("#rack");
  const totals = observed ? [] : data.requests.map((_, i) => totalsAt(data, i));
  const size = observed ? data.bins.length : totals.length;
  const full = observed ? sum(data.bins) : sum(data.requests);
  const lost = observed ? sum(data.rows.map((r) => sum(r.slow))) / 2 : sum(data.failedRequests);
  dock.innerHTML = render(23, {
    observed,
    events,
    bins: data.requests || [],
    alerts: data.failedRequests || [],
    queues: totals.map((t) => t.queue),
    pools: totals.map((t) => t.full),
    total: "Run · " + num(full) + (observed ? " calls" : " requests"),
    loss: num(lost) + (observed ? " ≥100 ms" : " failed") + " · " + ratio(lost, full),
  });
  const rows = data.rows.map((r) => ({
    ...r,
    id: r.name,
    city: cityName(r.name),
    label: roleName(r.name),
    peers: observed ? r.peers : peers(r.name),
    alerts: r.slow || r.failed,
    volume: sum(r.calls),
    metric: observed ? r.p99 : sum(r.failed),
  }));
  const byName = new Map(rows.map((r) => [r.id, r]));
  const cities = rows.some((r) => r.city);
  dock.classList.toggle("city-services", cities);
  const lanes = $("#lanes"),
    tracks = $("#tracks");
  let selected = "",
    term = "",
    matches = serviceSearch(""),
    scope = null,
    bin = 0,
    lo = 0,
    hi = size,
    order = source.order || (observed ? "volume" : "metric"),
    reverse = source.reverse ?? true;
  let heat = source.style === "heat",
    height = cities ? 34 : heat ? 24 : 30,
    filtered = [],
    start = -1,
    end = -1,
    ready = false;
  const current = () => !source.whole && (observed ? hi - lo < size : true);
  const read = (r, field) => {
    if (!current()) return r[field];
    const list = field === "metric" ? r.alerts : r.calls;
    return observed ? sum(list.slice(lo, hi)) : list[bin];
  };
  const values = (r) => [read(r, "volume"), num(read(r, "metric")) + (observed && !current() ? " ms" : "")];
  function draw(force = false) {
    const from = Math.max(0, Math.floor(tracks.scrollTop / height) - 3),
      to = Math.min(filtered.length, Math.ceil((tracks.scrollTop + tracks.clientHeight) / height) + 3);
    if (!force && from === start && to === end) {
      for (const el of lanes.children) {
        const [count, metric] = values(byName.get(el.dataset.row));
        el.lastElementChild.previousElementSibling.textContent = num(count);
        el.lastElementChild.textContent = metric;
      }
      return;
    }
    const focus = document.activeElement?.dataset.row;
    start = from;
    end = to;
    lanes.style.paddingTop = from * height + "px";
    lanes.style.height = height * filtered.length + "px";
    if (!filtered.length) {
      lanes.textContent = "No matching services";
      return;
    }
    lanes.innerHTML = render(24, {
      heat,
      rows: filtered.slice(from, to).map((r) => {
        const [volume, metric] = values(r);
        return {
          id: r.id,
          label: r.label,
          city: r.city,
          selected: r.id === selected,
          volume,
          metric,
          calls: r.calls,
          alerts: r.alerts,
          peers: r.peers,
        };
      }),
    });
    if (focus)
      Array.from(lanes.children)
        .find((b) => b.dataset.row === focus)
        ?.focus({ preventScroll: true });
  }
  function rank(reset = false) {
    const records = rows.filter(
      (r) =>
        (!scope || scope.has(r.id)) &&
        (!source.affected || (observed && !current() ? sum(r.alerts) : read(r, "metric")) > 0) &&
        matches(r.id),
    );
    const key = (r) => (order === "peers" ? r.peers : read(r, order));
    filtered = records.sort(
      (a, b) =>
        Number(b.id === selected) - Number(a.id === selected) ||
        (reverse ? -1 : 1) * (order === "name" ? a.id.localeCompare(b.id) : key(a) - key(b)) ||
        read(b, "volume") - read(a, "volume") ||
        a.id.localeCompare(b.id),
    );
    if (reset) tracks.scrollTop = 0;
    $("#matched").textContent = num(filtered.length);
    $("#track-total").setAttribute("aria-pressed", !!source.whole);
    $("#affected").setAttribute("aria-pressed", !!source.affected);
    $("#density").setAttribute("aria-pressed", heat);
    dock.classList.toggle("heat", heat);
    $("[data-order=metric]").textContent = observed ? (current() ? "≥100 ms" : "p99 RTT") : "Failed";
    for (const b of dock.querySelectorAll("[data-order]"))
      b.dataset.sort = b.dataset.order === order ? (reverse ? "↓" : "↑") : "";
    draw(true);
  }
  const coord = (el, x) => bucketAt(el, x, size);
  function setExpanded() {
    $("#rack-size").hidden = $("#activity").hidden = !!source.collapsed;
    $("#track-toggle").setAttribute("aria-expanded", !source.collapsed);
  }
  setExpanded();
  $("#track-toggle").onclick = () => {
    source.collapsed = !source.collapsed;
    setExpanded();
  };
  $("#density").onclick = () => {
    heat = !heat;
    height = cities ? 34 : heat ? 24 : 30;
    source.style = heat ? "heat" : "bars";
    rank(true);
  };
  $("#affected").onclick = () => {
    source.affected = !source.affected;
    rank(true);
  };
  $("#track-total").onclick = () => {
    source.whole = !source.whole;
    rank(true);
  };
  if (observed) $("#track-total").hidden = true;
  for (const b of dock.querySelectorAll("[data-order]"))
    b.onclick = () => {
      reverse = source.reverse = order === b.dataset.order ? !reverse : b.dataset.order !== "name";
      order = source.order = b.dataset.order;
      rank(true);
    };
  tracks.onscroll = () => draw();
  const grip = $("#rack-size");
  const adjust = (next) => {
    const limit = Math.max(80, Math.floor(page.querySelector(".net-stage").clientHeight * 0.52));
    source.height = Math.max(48, Math.min(limit, next));
    tracks.style.height = source.height + "px";
    grip.setAttribute("aria-valuemax", limit);
    grip.setAttribute("aria-valuenow", source.height);
  };
  let drag;
  grip.onpointerdown = (e) => {
    if (e.button) return;
    grip.setPointerCapture(e.pointerId);
    drag = { y: e.clientY, h: tracks.clientHeight };
  };
  grip.onpointermove = (e) => {
    if (grip.hasPointerCapture(e.pointerId)) adjust(drag.h + drag.y - e.clientY);
  };
  grip.onkeydown = (e) => {
    if (!["ArrowUp", "ArrowDown"].includes(e.key)) return;
    e.preventDefault();
    adjust(tracks.clientHeight + (e.key === "ArrowUp" ? 30 : -30));
  };
  grip.ondblclick = () => {
    tracks.style.height = "";
    source.height = null;
  };
  if (source.height) adjust(source.height);
  const resize = new ResizeObserver(() => {
    grip.setAttribute("aria-valuenow", tracks.clientHeight);
    grip.setAttribute(
      "aria-valuemax",
      Math.max(80, Math.floor(page.querySelector(".net-stage").clientHeight * 0.52)),
    );
    draw();
  });
  resize.observe(tracks);
  lanes.onclick = (e) => {
    const b = e.target.closest("[data-row]");
    if (!b) return;
    const pulse = e.target.closest(".pulse");
    if (pulse) {
      const i = coord(pulse, e.clientX);
      if (observed) selectWindow(i, i);
      else control.seek(i);
    }
    pick(b.dataset.row);
  };
  lanes.onpointermove = (e) => {
    const strip = e.target.closest(".pulse");
    if (!strip) return;
    const r = byName.get(strip.closest("button").dataset.row),
      i = coord(strip, e.clientX);
    strip.title =
      windowText(data, i) +
      " · " +
      num(r.calls[i]) +
      (observed ? " calls · " : " completed · ") +
      num(r.alerts[i]) +
      (observed ? " ≥100 ms" : " failed");
  };
  tracks.onkeydown = (e) => {
    if (!["ArrowUp", "ArrowDown"].includes(e.key)) return;
    e.preventDefault();
    const i = filtered.findIndex((r) => r.id === e.target.dataset.row) + (e.key === "ArrowUp" ? -1 : 1);
    if (!filtered[i]) return;
    if (i * height < tracks.scrollTop) tracks.scrollTop = i * height;
    if ((i + 1) * height > tracks.scrollTop + tracks.clientHeight)
      tracks.scrollTop = (i + 1) * height - tracks.clientHeight;
    draw();
    lanes.children[i - start]?.focus({ preventScroll: true });
  };
  let control;
  if (!observed) {
    const scale = $("#ticks");
    dock.classList.add("simulation");
    for (let j = 0; j <= 5; j++) {
      const span = document.createElement("span");
      const k = Math.round((j * (size - 1)) / 5);
      span.textContent = clock(j === 5 ? data.duration : k * data.width);
      span.style.left = (j === 5 ? 100 : (100 * k) / size) + "%";
      scale.append(span);
    }
    const slider = $("#sim-time"),
      tip = $("#time-tip");
    slider.onpointermove = (e) => {
      const i = coord(slider, e.clientX),
        t = totals[i];
      tip.textContent =
        windowText(data, i) + " · " + num(t.failed) + " failed · " + num(t.full) + " saturated links";
      tip.hidden = false;
      tip.style.left =
        Math.max(
          0,
          Math.min(
            slider.clientWidth - tip.offsetWidth,
            (i / size) * slider.clientWidth - tip.offsetWidth / 2,
          ),
        ) + "px";
    };
    slider.onpointerleave = () => (tip.hidden = true);
    if (source.at == null) {
      const start = totals.findIndex((t) => t.queue || t.failed || t.full);
      source.at = Math.max(0, start - 3) * data.width;
    }
    control = transport(dock, data, source, (i, running, dragging) => {
      bin = i;
      const t = totals[i];
      for (const field of ["requests", "queue", "full", "failed"])
        $("#now-" + field).textContent = num(t[field]);
      const failed = t.failed > 0 || data.rows.some((r) => r.failed[i] > 0);
      if ($("#sim-trace")) $("#sim-trace").disabled = !failed;
      $("#now-failed").disabled = !failed || !events;
      if (ready && ((!running && !dragging) || source.affected)) rank();
      else if (ready) draw();
      update(i, running, dragging);
    });
  }
  return {
    ...control,
    sync(id, filter, group, from, to) {
      const reset = id !== selected || term !== filter;
      if (term !== filter) matches = serviceSearch(filter);
      term = filter;
      selected = id;
      scope = group;
      if (observed) {
        lo = Math.floor(from / data.width);
        hi = Math.ceil(to / data.width);
        dock.style.setProperty("--at", (100 * lo) / size + "%");
        dock.style.setProperty("--extent", (100 * (hi - lo)) / size + "%");
        dock.classList.toggle("brushed", current());
      }
      if (reset && id) source.affected = false;
      ready = true;
      rank(reset);
    },
    stop() {
      control?.stop();
      resize.disconnect();
    },
  };
}
