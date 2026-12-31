// Draw recorded activity over the stable layout. A moving mark is a direction
// cue on a link with grants in this interval, never an individual request.
import { keyFor } from "./connections.js";
const tau = 2 * Math.PI;
const fmt = (n) => n.toLocaleString("en-US");
const blue = "#205bdd",
  amber = "#dc8504",
  purple = "#9b38ca",
  red = "#d33338";
function description(r, i) {
  return (
    fmt(r.calls[i]) +
    " operations · " +
    fmt(r.failed[i]) +
    " failed\n" +
    fmt(r.inflight[i]) +
    (r.workers[i] == null ? "" : " / " + fmt(r.workers[i])) +
    " workers · " +
    fmt(r.queue[i]) +
    " queued (peak)"
  );
}
function poolDescription(r, i) {
  if (r.pools) return r.pools.map((p) => p.protocol + " · " + poolDescription(p, i)).join("\n");
  return (
    fmt(r.grants[i]) +
    " lease grants · " +
    fmt(r.waiting[i]) +
    " waiting\n" +
    fmt(r.busy[i]) +
    " / " +
    fmt(r.limit) +
    " peak leases · " +
    fmt(r.full[i]) +
    " ms full"
  );
}

export function flows(page, cubic) {
  const canvas = page.querySelector("#pressure-layer"),
    marks = page.querySelector("#traffic-layer");
  if (!canvas) return null;
  const ctx = canvas.getContext("2d"),
    pen = marks.getContext("2d");
  let notes = [];
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  let width,
    height,
    frame = 0,
    last = 0,
    coords,
    particles = [],
    data,
    i,
    running = false,
    mode = "all";
  function size(w, h, ratio) {
    width = w;
    height = h;
    for (const c of [canvas, marks]) {
      c.width = Math.round(width * ratio);
      c.height = Math.round(height * ratio);
      c.getContext("2d").setTransform(ratio, 0, 0, ratio, 0, 0);
    }
    pen.lineCap = ctx.lineCap = "round";
  }
  function clearLabels(c) {
    for (const l of coords.labels) c.clearRect(l.left, l.top, l.w, l.h);
    if (c === pen) for (const l of notes) c.clearRect(l.left, l.top, l.w, l.h);
  }
  function animate(now) {
    frame = 0;
    if (running && !reduced.matches && particles.length) frame = requestAnimationFrame(animate);
    if (now - last < 25 && frame) return;
    last = now;
    pen.clearRect(0, 0, width, height);
    const moving = running && !reduced.matches;
    pen.beginPath();
    for (const { line, offset, pace, tail } of particles) {
      const t = moving ? 0.09 + 0.82 * ((now / pace + offset) % 1) : 0.62;
      const start = cubic(line, t - tail),
        end = cubic(line, t);
      pen.moveTo(start.x, start.y);
      pen.lineTo(end.x, end.y);
    }
    pen.strokeStyle = "#ffffffc9";
    pen.lineWidth = 3.7;
    pen.stroke();
    pen.strokeStyle = "#1648b7";
    pen.lineWidth = 1.85;
    pen.stroke();
    clearLabels(pen);
  }
  function arc(p, r, color, weight, value = 1) {
    ctx.beginPath();
    ctx.arc(p.x, p.y, r, -tau / 4, -tau / 4 + value * tau);
    ctx.strokeStyle = color;
    ctx.lineWidth = weight;
    ctx.stroke();
  }
  // Label measured peaks in the focused neighborhood without obscuring
  // service names. Placement is in screen pixels and shares the hit layout.
  function annotate() {
    const { points, lines, labels, hot, chosen } = coords;
    ctx.font = "550 11px Menlo, monospace";
    ctx.textBaseline = "middle";
    function note(p, text, color) {
      const w = Math.ceil(ctx.measureText(text).width) + 14,
        h = 20;
      for (const [x, y] of [
        [0, -31],
        [0, 32],
        [w / 2 + 20, 0],
        [-w / 2 - 20, 0],
        [0, 49],
        [0, -50],
      ]) {
        const left = Math.round(p.x + x - w / 2),
          top = Math.round(p.y + y - h / 2);
        if (left < 2 || left + w > width - 2 || top < 1 || top + h > height - 46) continue;
        if (
          [...labels, ...notes].some(
            (r) =>
              left < r.left + r.w + 2 &&
              left + w + 2 > r.left &&
              top < r.top + r.h + 2 &&
              top + h + 2 > r.top,
          )
        )
          continue;
        if (
          points.some(
            (q) =>
              hot.has(q.id) && q.x > left - 12 && q.x < left + w + 12 && q.y > top - 12 && q.y < top + h + 12,
          )
        )
          continue;
        notes.push({ left, top, w, h });
        ctx.beginPath();
        ctx.moveTo(p.x, p.y);
        ctx.lineTo(p.x + x, p.y + y);
        ctx.strokeStyle = color + "70";
        ctx.lineWidth = 1;
        ctx.stroke();
        ctx.beginPath();
        ctx.roundRect(left + 0.5, top + 0.5, w - 1, h - 1, 4);
        ctx.fillStyle = "#fffffffa";
        ctx.fill();
        ctx.stroke();
        ctx.fillStyle = color;
        ctx.fillText(text, left + 7, top + 11);
        return;
      }
    }
    for (const p of points
      .filter((p) => hot.has(p.id))
      .sort((a, b) => Number(b.id === chosen) - Number(a.id === chosen))) {
      if (p.node.tree && !p.node.in.length && p.id !== chosen) continue;
      const a = data.services.get(p.id);
      if (!a) continue;
      const text = [];
      if (a.queue[i] && ["all", "queue"].includes(mode)) text.push(fmt(a.queue[i]) + " queued");
      if (a.failed[i] && ["all", "failed"].includes(mode)) text.push(fmt(a.failed[i]) + " failed");
      if (text.length) note(p, text.join(" · "), text.at(-1).endsWith("failed") ? "#ab202e" : "#995000");
    }
    for (const line of lines.filter((l) => l.direct)) {
      const e = data.links.get(keyFor(line.edge));
      if (!e || mode === "failed") continue;
      if ((e.full[i] && mode !== "queue") || e.waiting[i]) {
        const at = cubic(line, 0.45);
        note(
          at,
          e.pools
            ? poolDescription(e, i)
            : fmt(e.busy[i]) +
                "/" +
                fmt(e.limit) +
                " leases" +
                (e.waiting[i] ? " · " + fmt(e.waiting[i]) + " waiting" : ""),
          "#802aa0",
        );
      }
    }
  }
  function draw() {
    if (!coords || !data || !width || !height) return;
    cancelAnimationFrame(frame);
    frame = 0;
    ctx.clearRect(0, 0, width, height);
    particles = [];
    notes = [];
    const { points, lines, dim } = coords;
    let ordinal = 0;
    for (const l of lines) {
      const m = data.links.get(keyFor(l.edge));
      if (!m) continue;
      const grants = m.grants[i],
        full = m.full[i],
        wait = m.waiting[i];
      const saturated = full > 0,
        blocked = wait > 0;
      const busy = saturated || blocked;
      if (!grants && !busy) continue;
      const context = dim && !l.direct && !coords.path;
      if (context && (!coords.actor || coords.z < 3)) continue;
      if (mode === "failed" || (mode === "queue" && !blocked) || (mode === "pools" && !busy)) continue;
      const { a, b, c, d } = l;
      const amount = Math.log2(1 + grants);
      const length = Math.hypot(a.x - b.x, a.y - b.y);
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.bezierCurveTo(c.x, c.y, d.x, d.y, b.x, b.y);
      ctx.strokeStyle = saturated ? purple : blocked ? amber : blue;
      ctx.lineWidth = busy ? 2.45 : Math.min(3.1, 0.8 + amount * 0.12);
      ctx.globalAlpha = context ? 0.17 : busy ? 0.9 : dim ? 0.63 : l.local ? 0.46 : 0.26;
      ctx.stroke();
      if (busy && !context) {
        const at = cubic(l, 0.28);
        ctx.globalAlpha = 1;
        ctx.fillStyle = blocked ? amber : purple;
        ctx.fillRect(at.x - 3.1, at.y - 3.1, 6.2, 6.2);
        ctx.strokeStyle = "white";
        ctx.lineWidth = 0.9;
        ctx.strokeRect(at.x - 3.1, at.y - 3.1, 6.2, 6.2);
      }
      if (!context && grants && length >= 12) {
        const density = Math.min(4, 1 + Math.floor(Math.min(amount / 4, length / 130)));
        for (let j = 0; j < density; j++)
          particles.push({
            line: l,
            offset: (ordinal * 0.618 + j / density) % 1,
            pace: Math.min(3500, 680 + length * 4),
            tail: Math.min(0.11, 6 / length),
          });
      }
      ordinal++;
    }
    ctx.globalAlpha = 1;
    for (const p of points) {
      if (dim && !coords.hot.has(p.id) && !coords.path) continue;
      const r = data.services.get(p.id);
      if (!r) continue;
      const failed = r.failed[i],
        queue = r.queue[i];
      if (queue && ["all", "queue"].includes(mode)) {
        const radius = p.r + 4 + Math.min(7, Math.log2(queue + 1));
        arc(p, radius, amber + "3b", 5);
        arc(p, radius, amber, 2.6, Math.min(1, 0.15 + Math.log2(1 + queue) / 6));
      }
      if (failed && ["all", "failed"].includes(mode)) {
        if (p.node.tree && !dim && !p.node.in.length) {
          ctx.fillStyle = red;
          ctx.beginPath();
          ctx.arc(p.x, p.y, p.r + 1, 0, tau);
          ctx.fill();
          continue;
        }
        arc(p, p.r + 2, red + "37", 5);
        arc(p, p.r + 1.6, red, 1.9);
        ctx.fillStyle = red;
        ctx.beginPath();
        ctx.arc(p.x, p.y, Math.max(1.7, p.r - 0.5), 0, tau);
        ctx.fill();
      }
    }
    clearLabels(ctx);
    if (coords.actor && coords.z > 2.2 && !coords.path) annotate();
    last = 0;
    animate(performance.now());
  }
  return {
    size,
    suspend() {
      // The exact request has a separate time scale. Retain the latest bin
      // but wait for the system layout before drawing aggregate traffic.
      coords = null;
      cancelAnimationFrame(frame);
      frame = 0;
      particles = [];
      notes = [];
      ctx.clearRect(0, 0, width, height);
      pen.clearRect(0, 0, width, height);
    },
    layout(layout) {
      coords = layout;
      draw();
    },
    show(tracks, bin, playing, layer) {
      data = tracks;
      i = bin;
      running = playing;
      mode = layer;
      draw();
    },
    tip(n, e) {
      if (!data) return "";
      const r = n ? data.services.get(n.id) : data.links.get(keyFor(e));
      return r ? (n ? description(r, i) : poolDescription(r, i)) : "";
    },
    stop() {
      cancelAnimationFrame(frame);
      frame = 0;
      running = false;
    },
  };
}
