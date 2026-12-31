import { asPs, beforeEnd, binAt, onGrid, timeText } from "./timing.js";
import { keyFor, poolId } from "./connections.js";

export const intervalAt = (at, width, duration) =>
  Math.max(0, Math.min(Math.ceil(asPs(duration) / asPs(width)) - 1, binAt(at, width)));
export function episodes(series) {
  return series.flatMap((v, i) => (v > 0 && !series[i - 1] ? [i] : []));
}
// One map arrow can carry multiple protocols. Only lease grants add.
// Keep every pool in the inspector and compute highlights from peak values.
export function indexMotion(data) {
  const links = new Map();
  for (const edge of data.edges) {
    const id = keyFor(edge);
    const prev = links.get(id);
    if (!prev) {
      links.set(id, edge);
      continue;
    }
    const pools = [...(prev.pools ?? [prev]), edge];
    const aggregate = { source: edge.source, target: edge.target, pools };
    for (const key of ["grants", "waiting", "busy", "full", "touch"]) {
      aggregate[key] = edge[key].map((v, i) =>
        key === "grants" ? prev[key][i] + v : Math.max(prev[key][i], v),
      );
    }
    links.set(id, aggregate);
  }
  return {
    ...data,
    pools: new Map(data.edges.map((p) => [poolId(p), p])),
    services: new Map(data.rows.map((r) => [r.name, r])),
    links,
  };
}
export function totalsAt(data, i) {
  const t = {
    requests: data.requests[i],
    failed: data.failedRequests[i],
    queue: 0,
    full: 0,
    grants: 0,
    waiting: 0,
  };
  for (const a of data.rows) t.queue = Math.max(t.queue, a.queue[i]);
  for (const e of data.edges) {
    t.grants += e.grants[i];
    t.full += Number(e.full[i] > 0);
    t.waiting = Math.max(t.waiting, e.waiting[i]);
  }
  return t;
}
export function clock(t) {
  if (t === 0) return "0s";
  if (t < 1000 || !Number.isInteger(t)) return timeText(t) + " ms";
  return +(t / 1000).toFixed(3) + "s";
}
export const windowText = (data, i) =>
  clock(i * data.width) + " – " + clock(Math.min(data.duration, (i + 1) * data.width));

// Only the local playhead interpolates. Resource readings stay in their
// half-open interval, including when a single frame crosses many buckets.
export function transport(root, data, source, update) {
  const $ = (s) => root.querySelector(s),
    slider = $("#sim-time"),
    play = $("#sim-play"),
    speed = $("#sim-speed");
  const last = data.requests.length - 1,
    starts = episodes(data.failedRequests);
  const toInterval = (t) => intervalAt(t, data.width, data.duration);
  const finalStart = onGrid(last * data.width);
  let at = beforeEnd(source.at ?? 0, data.duration),
    frame = 0,
    anchor = 0,
    old = -1,
    dragging = false;
  speed.value = source.rate ?? (data.duration <= 5000 ? "0.1" : data.duration >= 60000 ? "2" : "1");
  slider.max = last;
  const events = new AbortController();
  const button = (key, value) => ($(key).disabled = value);
  function notify(force = false) {
    const i = toInterval(at);
    source.at = at;
    const position =
      (i + Math.min(0.999, (at - i * data.width) / Math.min(data.width, data.duration - i * data.width))) /
      data.requests.length;
    root.style.setProperty("--at", 100 * position + "%");
    if (force || i !== old) {
      old = i;
      slider.value = i;
      slider.setAttribute("aria-valuenow", i);
      slider.setAttribute("aria-valuetext", windowText(data, i));
      $("#sim-now").textContent = windowText(data, i);
      button("#sim-prev", i === 0);
      button("#sim-next", i === last);
      update(i, !!frame, dragging);
    }
  }
  function advance(now) {
    if (!frame) return;
    at += Math.max(0, now - anchor) * Number(speed.value);
    anchor = now;
    if (at >= data.duration) {
      at = finalStart;
      pause();
      return;
    }
    frame = requestAnimationFrame(advance);
    notify();
  }
  function toggle() {
    if (frame) {
      pause();
      return;
    }
    if (at >= finalStart) at = 0;
    anchor = performance.now();
    frame = requestAnimationFrame(advance);
    play.setAttribute("aria-label", "Pause simulation");
    play.title = "Pause · Space";
    root.classList.add("running");
    notify(true);
  }
  function pause() {
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    root.classList.remove("running");
    play.setAttribute("aria-label", "Play simulation");
    play.title = "Play · Space";
    notify(true);
  }
  function seek(i) {
    at = onGrid(Math.max(0, Math.min(last, i)) * data.width);
    pause();
  }
  function loss() {
    const i = toInterval(at);
    const target = starts.find((t) => t > i) ?? starts[0];
    if (target != null) seek(target);
  }
  play.onclick = toggle;
  $("#sim-prev").onclick = () => seek(toInterval(at) - 1);
  $("#sim-next").onclick = () => seek(toInterval(at) + 1);
  $("#sim-loss").onclick = loss;
  button("#sim-loss", !starts.length);
  speed.onchange = () => {
    source.rate = speed.value;
  };
  slider.onpointerdown = (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    slider.focus({ preventScroll: true });
    dragging = true;
    slider.setPointerCapture(e.pointerId);
    seek(bucketAt(slider, e.clientX, last + 1));
  };
  slider.addEventListener(
    "pointermove",
    (e) => {
      if (!dragging || !slider.hasPointerCapture(e.pointerId)) return;
      const i = bucketAt(slider, e.clientX, last + 1);
      if (i !== old) seek(i);
    },
    { signal: events.signal },
  );
  slider.onpointerup =
    slider.onpointercancel =
    slider.onlostpointercapture =
      () => {
        if (!dragging) return;
        dragging = false;
        notify(true);
      };
  slider.oninput = () => {
    if (!dragging) seek(Number(slider.value));
    else slider.value = old;
  };
  slider.onkeydown = (e) => {
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      seek(toInterval(at) + (e.key === "ArrowRight" ? 1 : -1));
    }
  };
  document.addEventListener(
    "visibilitychange",
    () => {
      if (document.hidden && frame) pause();
    },
    { signal: events.signal },
  );
  notify();
  return {
    toggle,
    seek,
    pause() {
      if (frame) pause();
    },
    step(dir) {
      seek(toInterval(at) + dir);
    },
    stop() {
      events.abort();
      cancelAnimationFrame(frame);
      frame = 0;
    },
  };
}

// A pressure interval is a union of measurements on ONE resource. Its
// endpoints are bucket boundaries; causality requires request-level evidence.
export function pressure(data) {
  const rows = [];
  for (const a of data.rows) {
    const starts = episodes(a.queue.map((q, i) => q || a.workerFull[i] || a.failed[i]));
    if (starts.length) rows.push({ actor: a, starts });
  }
  for (const edge of data.edges) {
    const starts = episodes(edge.full.map((v, i) => v || edge.waiting[i]));
    if (starts.length) rows.push({ edge, starts });
  }
  return rows.sort((a, b) => a.starts[0] - b.starts[0]);
}
export function recent({ actor: a, edge: e, starts }, i) {
  const n = (v) => v.toLocaleString("en-US");
  const label = a
    ? a.failed[i]
      ? n(a.failed[i]) + " failed"
      : a.queue[i]
        ? n(a.queue[i]) + " queued"
        : a.workerFull[i]
          ? "Full"
          : ""
    : e.waiting[i]
      ? n(e.waiting[i]) + " waiting"
      : e.full[i]
        ? "Full"
        : "";
  const prior = starts.findLast((t) => t <= i);
  return {
    label: label || (prior == null ? "Later" : "Clear"),
    active: !!label,
    at: label ? prior : (starts.find((t) => t > i) ?? prior),
  };
}
export function bucketAt(el, x, size) {
  const box = el.getBoundingClientRect();
  return Math.min(size - 1, Math.max(0, Math.floor(((x - box.left) * size) / box.width)));
}
