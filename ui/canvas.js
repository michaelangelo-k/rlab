// Device pixels, hit testing and camera state live at the browser boundary.
// Never recompute communities when a filter, time cursor or selection changes.
import { flows } from "./flow.js";
import { corridors } from "./paths.js";
import { keyFor } from "./connections.js";
import { cityName, roleName, serviceName } from "./display.js";
const sans = '-apple-system, BlinkMacSystemFont, "Segoe UI", Arial, sans-serif';
const palette = ["#315cb8", "#147e7d", "#7259b3", "#aa6b43", "#256580", "#9c5364", "#39664b", "#576594"];
const ink = "#1d293f",
  incoming = "#067e7e",
  outgoing = "#5045dd",
  alarm = "#d84d28";
const extent = (n, lo, hi) => Math.max(lo, Math.min(n, hi));
const distance = (a, b) => Math.hypot(a.x - b.x, a.y - b.y);
const number = (n) => n.toLocaleString("en-US");
const color = (n) => palette[n.group % palette.length];
const tau = 2 * Math.PI;
function curve(a, b, path) {
  const dx = b.x - a.x,
    dy = b.y - a.y,
    length = Math.hypot(dx, dy);
  const bend = path || a.node.tree ? 0 : Math.min(50, length * 0.12);
  if (a === b) return { a, b, c: { x: a.x - 46, y: a.y - 55 }, d: { x: a.x + 46, y: a.y - 55 } };
  const x = (dy / length) * bend,
    y = (-dx / length) * bend;
  const f = path ? 0.5 : 0.36;
  return {
    a,
    b,
    c: { x: a.x + dx * f + x, y: a.y + (path ? 0 : dy * f) + y },
    d: { x: b.x - dx * f + x, y: b.y - (path ? 0 : dy * f) + y },
  };
}
function cubic({ a, b, c, d }, t) {
  const q = 1 - t,
    w = 3 * q * t;
  return {
    x: q ** 3 * a.x + w * (q * c.x + t * d.x) + t ** 3 * b.x,
    y: q ** 3 * a.y + w * (q * c.y + t * d.y) + t ** 3 * b.y,
  };
}

// Project operations onto the existing service coordinates. The topology
// may collapse retries onto one link. Its direction and membership come
// exclusively from the caller IDs recovered for this request.
function projectRequest(trace, model) {
  const operations = new Map(),
    services = new Map(),
    links = new Map(),
    callers = new Map();
  function add(map, key, value) {
    if (!map.has(key)) map.set(key, []);
    map.get(key).push(value);
  }
  for (const [i, hop] of trace.hops.entries()) {
    const operation = { hop, order: i + 1, outcome: operationState(hop, trace.end) };
    operations.set(hop.id, operation);
    if (hop.service) add(services, hop.service, operation);
  }
  for (const edge of trace.edges) {
    add(links, keyFor(edge), { ...operations.get(edge.operation), edge });
    callers.set(edge.operation, edge.parent);
  }
  const firstCity = cityName(trace.hops[0]?.service ?? "");
  const city = firstCity && trace.hops.every((h) => cityName(h.service ?? "") === firstCity) ? firstCity : "";
  return { trace, city, services, links, callers, nodes: model.nodes.filter((n) => services.has(n.id)) };
}

function operationState(hop, tick) {
  const muted = "#65738a";
  if (hop.start != null && tick < hop.start) return { text: "Later", color: muted, future: true };
  if (hop.detached != null && hop.detached <= tick && (hop.released == null || tick < hop.released))
    return { text: "Detached", color: "#995000" };
  if (hop.end == null) return { text: "No outcome", color: muted };
  if (tick < hop.end) return { text: "Active", color: "#205bdd" };
  const text =
    hop.outcome === "ok" ? "OK" : hop.outcome.replaceAll("_", " ").replace(/^./, (c) => c.toUpperCase());
  if (["ok", "2xx", "3xx"].includes(hop.outcome)) return { text, color: "#087d73" };
  if (hop.outcome === "cancelled") return { text, color: muted };
  return { text, color: hop.outcome === "downstream" ? "#5450be" : "#c33b33" };
}

export function viewport(page, select) {
  const $ = (s) => page.querySelector(s),
    canvas = $("canvas"),
    ctx = canvas.getContext("2d"),
    tip = $("#net-tip");
  const flow = flows(page, cubic);
  let spread = 1,
    data,
    width,
    height,
    scale,
    camera,
    following,
    previous,
    drag,
    hover,
    frame = 0,
    labels = [],
    points = [],
    lines = [],
    anchor;
  const fingers = new Map();
  function fit() {
    const nodes = data.nodes;
    const xs = nodes.map((n) => n.x),
      ys = nodes.map((n) => n.y);
    const minX = Math.min(...xs),
      maxX = Math.max(...xs),
      minY = Math.min(...ys),
      maxY = Math.max(...ys);
    scale = Math.min(
      (width - (data.path || nodes.length < 30 ? 150 : 60)) / Math.max(1, maxX - minX),
      (height - (data.path ? 132 : 94)) / Math.max(1, maxY - minY),
      2.3,
    );
    scale = Math.max(0.02, scale);
    spread =
      data.path || nodes.length < 30 ? 1 : extent((width - 90) / Math.max(1, (maxX - minX) * scale), 1, 1.55);
    if (following?.nodes.length) {
      // Keep the system's aspect ratio so landmarks retain their bearings.
      const xs = following.nodes.map((n) => n.x),
        ys = following.nodes.map((n) => n.y);
      const x = Math.min(...xs),
        y = Math.min(...ys);
      const w = Math.max(...xs) - x,
        h = Math.max(...ys) - y;
      scale = Math.max(
        0.02,
        Math.min(
          (width - Math.min(196, width * 0.3)) / Math.max(1, w * spread),
          (height - Math.min(142, height * 0.4)) / Math.max(1, h),
          6,
        ),
      );
      return { x: x + w / 2, y: y + h / 2, z: 1 };
    }
    return { x: (minX + maxX) / 2, y: (minY + maxY) / 2, z: 1 };
  }
  function size() {
    width = canvas.clientWidth;
    height = canvas.clientHeight;
    const ratio = Math.min(3, window.devicePixelRatio || 1);
    flow?.size(width, height, ratio);
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    if (data) {
      fit();
      invalidate();
    }
  }
  function circle(x, y, r, fill, stroke, line = 1) {
    ctx.beginPath();
    ctx.arc(x, y, r, 0, tau);
    if (fill) {
      ctx.fillStyle = fill;
      ctx.fill();
    }
    if (stroke) {
      ctx.lineWidth = line;
      ctx.strokeStyle = stroke;
      ctx.stroke();
    }
  }
  function edgeLine(line, col, alpha, w, arrow) {
    const { a, b, c, d } = line;
    ctx.globalAlpha = alpha;
    ctx.strokeStyle = col;
    ctx.lineWidth = w;
    ctx.beginPath();
    ctx.moveTo(a.x, a.y);
    ctx.bezierCurveTo(c.x, c.y, d.x, d.y, b.x, b.y);
    ctx.stroke();
    if (!arrow || (a !== b && distance(a, b) < a.r + b.r + 7)) return;
    const l = distance(b, d),
      dx = (b.x - d.x) / l,
      dy = (b.y - d.y) / l;
    const x = b.x - dx * (b.r + 1.6),
      y = b.y - dy * (b.r + 1.6),
      s = Math.min(10, 4 + w * 1.6);
    ctx.fillStyle = col;
    ctx.beginPath();
    ctx.moveTo(x, y);
    ctx.lineTo(x - s * dx - 0.45 * s * dy, y - s * dy + 0.45 * s * dx);
    ctx.lineTo(x - s * dx + 0.45 * s * dy, y - s * dy - 0.45 * s * dx);
    ctx.closePath();
    ctx.fill();
  }
  function drawRequest(map) {
    const { selectedId, tick, services, links, callers, city } = following;
    // At repeated services prefer the selected operation's actual caller
    // over a more recent sibling. Keep every attempt in the call tree.
    const ancestry = new Map();
    for (let id = selectedId; id != null; id = callers.get(id)) ancestry.set(id, ancestry.size);
    function current(group) {
      let item = group[0];
      let priority = Infinity;
      for (const op of group) {
        const depth = ancestry.get(op.hop.id);
        if (depth < priority) {
          priority = depth;
          item = op;
        } else if (priority === Infinity && op.hop.start != null && op.hop.start <= tick) item = op;
      }
      return item;
    }
    for (const e of data.edges) {
      const a = map.get(e.source),
        b = map.get(e.target);
      if (
        Math.min(a.x, b.x) > width + 60 ||
        Math.max(a.x, b.x) < -60 ||
        Math.min(a.y, b.y) > height + 60 ||
        Math.max(a.y, b.y) < -60
      )
        continue;
      edgeLine(curve(a, b, false), "#7990af", 0.22, 1, false);
    }
    ctx.globalAlpha = 0.24;
    for (const p of points) if (!services.has(p.id)) circle(p.x, p.y, Math.min(6, p.r), color(p.node));
    points = points.filter((p) => services.has(p.id));
    for (const [service, group] of services) {
      const p = map.get(service);
      if (!p) continue;
      const { hop, order, outcome } = current(group);
      p.state = operationState(hop, tick);
      p.operation = hop.id;
      p.order = order;
      p.chosen = hop.id === selectedId;
      p.named = !!cityName(service);
      p.name = city ? roleName(service) : serviceName(service);
      if (!p.named && service.length > 24) p.name = service.slice(0, 23) + "…";
      const count = group.length > 1 ? " · " + group.length + " ops" : "";
      p.status = p.state.text + count;
      // Reserve room for the eventual outcome so labels stay still while
      // the request clock crosses the operation's start and end.
      p.result = outcome.text + count;
      p.r = p.chosen ? 16 : 12;
    }
    for (const group of links.values()) {
      const { edge, hop } = current(group);
      const a = map.get(edge.source),
        b = map.get(edge.target);
      if (a && b) lines.push({ ...curve(a, b, false), edge, state: operationState(hop, tick) });
    }
    lines.sort((a, b) => Number(a.edge.operation === selectedId) - Number(b.edge.operation === selectedId));
    for (const line of lines) {
      const { state, edge } = line;
      const weight = edge.operation === selectedId ? 3 : 2;
      edgeLine(line, "#fff", 0.93, weight + 3, false);
      if (state.future) ctx.setLineDash([5, 4]);
      edgeLine(line, state.color, state.future ? 0.58 : 1, weight, true);
      ctx.setLineDash([]);
    }
    ctx.globalAlpha = 1;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    points.sort((a, b) => Number(a.chosen) - Number(b.chosen));
    for (const p of points) {
      const { x, y, state, chosen } = p;
      if (chosen) circle(x, y, 16, "#fff", state.color, 1.8);
      circle(x, y, 12, state.future ? "#fff" : state.color, state.future ? state.color : "#fff", 1.5);
      ctx.fillStyle = state.future ? state.color : "#fff";
      ctx.font = "600 " + Math.min(12, 32 / String(p.order).length) + "px Menlo, monospace";
      ctx.fillText(String(p.order), x, y + 0.5);
    }
    requestLabels(city);
  }
  function requestLabels(city) {
    // Prefer a nearby name in the open space beside the route. Keep the
    // selected operation legible first, then fill in its neighbors.
    let heading = 0;
    if (city) {
      ctx.font = "600 14px " + sans;
      ctx.textAlign = "left";
      ctx.strokeStyle = "#f7f9fc";
      ctx.lineWidth = 5;
      ctx.strokeText(city, 18, 21);
      ctx.fillStyle = ink;
      ctx.fillText(city, 18, 21);
      ctx.textAlign = "center";
      heading = ctx.measureText(city).width + 30;
    }
    const nameFont = (p) => (p.named ? "600 13px " + sans : "600 12px Menlo, monospace");
    const statusFont = (p) => (p.named ? "500 12px " + sans : "11px Menlo, monospace");
    const blockers = points.map(({ x, y }) => ({ x, y, r: 16 }));
    if (lines.length < 50)
      for (const line of lines) for (let t = 0.1; t < 1; t += 0.1) blockers.push({ ...cubic(line, t), r: 4 });
    for (const p of points.slice().reverse()) {
      if (labels.length >= 50) break;
      ctx.font = nameFont(p);
      const w = ctx.measureText(p.name).width;
      ctx.font = statusFont(p);
      const status = Math.max(...[p.result, p.status, "Active"].map((s) => ctx.measureText(s).width));
      const box = { w: Math.ceil(Math.max(w, status)) + 18, h: 40 };
      let found = false;
      for (const gap of [23, 45, 67, 89]) {
        const dx = box.w / 2 + gap,
          dy = box.h / 2 + gap;
        for (const [x, y] of [
          [0, -dy],
          [0, dy],
          [dx, 0],
          [-dx, 0],
          [dx, dy],
          [-dx, dy],
          [dx, -dy],
          [-dx, -dy],
        ]) {
          const cx = p.x + x,
            cy = p.y + y;
          const left = Math.round(cx - box.w / 2),
            top = Math.round(cy - box.h / 2);
          if (
            left < 3 ||
            (left < heading && top < 38) ||
            left + box.w > width - 3 ||
            top < 3 ||
            top + box.h > height - 4 ||
            (top + box.h > height - 50 && (left < 245 || left + box.w > width - 175))
          )
            continue;
          if (
            labels.some(
              (l) =>
                left < l.left + l.w + 5 &&
                left + box.w + 5 > l.left &&
                top < l.top + l.h + 5 &&
                top + box.h + 5 > l.top,
            )
          )
            continue;
          if (
            blockers.some(
              (q) => Math.abs(q.x - cx) < q.r + box.w / 2 + 3 && Math.abs(q.y - cy) < q.r + box.h / 2 + 3,
            )
          )
            continue;
          labels.push({ ...box, left, top, point: p });
          if (gap > 23 || (x && y)) {
            const d = Math.hypot(x, y);
            ctx.beginPath();
            ctx.moveTo(p.x + (x * p.r) / d, p.y + (y * p.r) / d);
            ctx.lineTo(cx, cy);
            ctx.strokeStyle = p.state.color + "77";
            ctx.lineWidth = 1;
            ctx.stroke();
          }
          found = true;
          break;
        }
        if (found) break;
      }
    }
    for (const { left, top, w, h, point: p } of labels) {
      ctx.fillStyle = "#fff";
      ctx.strokeStyle = p.chosen ? p.state.color : "#cdd7e5";
      ctx.lineWidth = p.chosen ? 1.5 : 1;
      ctx.beginPath();
      ctx.roundRect(left + 0.5, top + 0.5, w, h, 5);
      ctx.fill();
      ctx.stroke();
      ctx.fillStyle = ink;
      ctx.font = nameFont(p);
      ctx.fillText(p.name, left + w / 2, top + 13);
      ctx.fillStyle = p.state.color;
      ctx.font = statusFont(p);
      ctx.fillText(p.status, left + w / 2, top + 28);
    }
  }
  function draw() {
    frame = 0;
    if (!width || !height || !data) return;
    ctx.clearRect(0, 0, width, height);
    const { actor, edge, active, observed, path, filtered } = data;
    const { x, y, z } = camera,
      k = scale * z;
    const compact = width < 620;
    const focus = hover?.id;
    const selected = focus ? null : (hover?.edge ?? edge);
    const chosen = focus || selected?.source || actor;
    // Only retain complete routes through a hovered service in a corridor.
    let through = hover?.chain ?? data.chain;
    if (path && focus && !selected) {
      through = new Set([
        ...corridors(data.edges, actor, focus).edges,
        ...corridors(data.edges, focus, data.destination).edges,
      ]);
    }
    const hot = new Set(selected ? [selected.source, selected.target] : [chosen]);
    const dim = Boolean(chosen || selected || active);
    points = [];
    lines = [];
    labels = [];
    const map = new Map();
    for (const node of data.nodes) {
      const weight = Math.log2(1 + (observed ? node.calls : new Set([...node.in, ...node.out]).size));
      const r = path
        ? 10
        : extent((1.95 + weight * 0.35) * extent(scale ** 0.5, 0.57, 1.35) * Math.pow(z, 0.31), 2.2, 17);
      const p = {
        node,
        id: node.id,
        r,
        x: width / 2 + (node.x - x) * k * spread,
        y: height / 2 - 13 + (node.y - y) * k,
      };
      if (p.id === chosen) p.r += 2;
      map.set(p.id, p);
      if (p.x > -18 && p.y > -18 && p.x < width + 18 && p.y < height + 18) points.push(p);
    }
    if (following) {
      drawRequest(map);
      $("#net-fit").textContent = Math.round(100 * z) + "%";
      return;
    }
    for (const link of data.edges) {
      const a = map.get(link.source),
        b = map.get(link.target);
      const direct = selected
        ? selected === link
        : through
          ? through.has(link)
          : focus
            ? focus === a.id || focus === b.id
            : active?.has(link);
      if (direct) {
        hot.add(a.id);
        hot.add(b.id);
      }
      if (
        Math.min(a.x, b.x) > width + 70 ||
        Math.max(a.x, b.x) < -70 ||
        Math.min(a.y, b.y) > height + 70 ||
        Math.max(a.y, b.y) < -70
      )
        continue;
      lines.push({ ...curve(a, b, path), edge: link, direct, local: a.node.group === b.node.group });
    }
    const tree = actor && !path && map.get(actor)?.node.tree;
    if (tree && !selected && !focus) {
      const group = map.get(actor).node.group;
      for (const p of points) if (p.node.group === group) hot.add(p.id);
      for (const l of lines) if (l.a.node.group === group) l.direct = true;
    }
    const origins = [];
    for (const p of map.values()) {
      const group = (origins[p.node.group] ??= { x: 0, y: 0, n: 0, points: [] });
      group.x += p.x;
      group.y += p.y;
      group.n++;
      group.points.push(p);
    }
    for (const g of origins)
      if (g) {
        g.x /= g.n;
        g.y /= g.n;
      }
    const bundleCount = new Map();
    if (!data.actor && !filtered && !path && z < 2) {
      const mix = extent(2 - z, 0, 1);
      for (const line of lines) {
        const { a, b, c, d, local } = line;
        if (local) continue;
        const s = origins[a.node.group],
          t = origins[b.node.group];
        if (!s || !t) continue;
        const key = a.node.group + ">" + b.node.group;
        line.key = key;
        bundleCount.set(key, (bundleCount.get(key) || 0) + 1);
        const dx = t.x - s.x,
          dy = t.y - s.y;
        const bend = Math.min(0.14, 85 / Math.hypot(dx, dy));
        const separation = 0.285;
        c.x += mix * (s.x + dx * 0.33 + dy * bend + separation * (s.x - a.x) - c.x);
        c.y += mix * (s.y + dy * 0.33 - dx * bend + separation * (s.y - a.y) - c.y);
        d.x += mix * (t.x - dx * 0.33 + dy * bend + separation * (t.x - b.x) - d.x);
        d.y += mix * (t.y - dy * 0.33 - dx * bend + separation * (t.y - b.y) - d.y);
      }
    }
    if (!filtered && !data.actor && !data.nodes[0]?.tree && data.nodes.length > 80 && z < 2)
      for (const g of origins)
        if (g && g.n > 1) {
          let points = g.points;
          let ring = [];
          for (let theta = 0; theta < tau; theta += tau / 72) {
            const dx = Math.cos(theta),
              dy = Math.sin(theta);
            let far = -Infinity,
              p;
            for (const q of points) {
              const proj = q.x * dx + q.y * dy + q.r;
              if (proj > far) {
                far = proj;
                p = q;
              }
            }
            ring.push({ x: p.x + (p.r + 8) * dx, y: p.y + (p.r + 8) * dy });
          }
          ctx.beginPath();
          for (const p of ring) ctx.lineTo(p.x, p.y);
          ctx.closePath();
          ctx.fillStyle = color(points[0].node) + "09";
          ctx.strokeStyle = color(points[0].node) + "2e";
          ctx.lineWidth = 0.85;
          ctx.fill();
          ctx.stroke();
        }
    // Layer quiet cross-community links below the active investigation.
    const painted = [];
    for (const line of lines) {
      const { a, b, edge: e, local, direct } = line;
      const w = Math.log2(1 + (e.calls ?? e.config.length));
      if (direct || path) {
        painted.push(line);
        continue;
      }
      const emphasized = filtered || data.nodes.length < 40;
      const col = local ? color(a.node) : "#667c9c";
      const alpha = dim
        ? local
          ? 0.105
          : 0.045
        : emphasized
          ? 0.56
          : local
            ? 0.6
            : 0.095 / Math.max(1, Math.sqrt((bundleCount.get(line.key) || 0) * 0.24));
      edgeLine(
        line,
        col,
        Math.min(0.86, alpha * Math.sqrt(z)),
        0.65 + (local ? 0.085 : 0.045) * w,
        z > 2.2 || emphasized,
      );
    }
    for (const line of painted) {
      const { a, b, edge: e, direct } = line;
      const col =
        selected === e
          ? ink
          : path
            ? color(a.node)
            : b.id === chosen
              ? incoming
              : a.id === chosen
                ? outgoing
                : "#5971a2";
      const w = Math.log2(1 + (e.calls ?? e.config.length));
      edgeLine(
        line,
        col,
        path && !direct && (selected || through) ? 0.17 : !selected && painted.length > 45 ? 0.62 : 0.87,
        (selected === e ? 2.35 : path ? 1.26 : 0.96) + 0.135 * w,
        true,
      );
    }
    const must = (p) => hot.has(p.id) || (path && !through && !selected);
    const visible = (p) => must(p) || (!dim && (!filtered || p.node.in.length + p.node.out.length > 0));
    for (const p of points) {
      const { id, x, y, node, r } = p;
      const accent = chosen === id;
      const fill = accent ? ink : color(node);
      ctx.globalAlpha = visible(p) ? 1 : dim ? 0.24 : 0.16;
      if (node.lead || accent) circle(x, y, r + 1.9, "#ffffffce", fill + "aa", 1.05);
      circle(x, y, r, fill, "#fff", r > 5 ? 1.2 : 0.88);
      if (accent) circle(x, y, r + 4, null, ink, 1.8);
      if (node.slow > 0 || (!flow && node.failed > 0))
        circle(x + r * 0.75, y - r * 0.75, extent(r * 0.48, 1.8, 3.8), alarm, "#fff", 0.8);
    }
    ctx.globalAlpha = 1;
    const occupied = [];
    const large = data.nodes.length > 80;
    const overview = !dim && !filtered && z < 1.38;
    const cities = overview && origins.some((g) => g && cityName(g.points[0].id));
    const limit =
      path || tree || cities
        ? Infinity
        : Math.max(6, Math.round(((width * height) / 25000) * Math.min(z ** 1.7, 10)));
    const rank = (p) =>
      (p.id === chosen ? 1e6 : 0) +
      (must(p) ? 1e5 : 0) +
      (p.node.lead ? 1e4 : 0) +
      p.node.in.length +
      p.node.out.length +
      p.r;

    ctx.font = "590 11px Menlo, monospace";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    function badge(name, cx, cy, fill, bold, point) {
      const w = ctx.measureText(name).width + 14,
        h = 21;
      const left = cx - w / 2,
        top = cy - h / 2;
      if (
        left < 1 ||
        top < 1 ||
        left + w > width - 1 ||
        top + h > height - 2 ||
        (cy > height - 48 && (cx < 230 || cx > width - 205))
      )
        return false;
      if (
        occupied.some(
          (r) => Math.abs(r.x - cx) < (r.w + w) / 2 + 4 && Math.abs(r.y - cy) < h + (tree ? 0 : 4),
        )
      )
        return false;
      occupied.push({ x: cx, y: cy, w });
      if (point) labels.push({ left, top, w, h, point });
      if (!bold && point && z < 1.38 && !dim && !filtered && !compact) {
        ctx.lineWidth = 4.5;
        ctx.lineJoin = "round";
        ctx.strokeStyle = "#f8fafc";
        ctx.strokeText(name, cx, cy + 0.6);
        ctx.fillStyle = "#233249";
        ctx.fillText(name, cx, cy + 0.6);
        return true;
      }
      ctx.fillStyle = bold ? ink : "#fffffff2";
      ctx.strokeStyle = bold ? ink : "#ced6e3";
      ctx.lineWidth = 0.8;
      ctx.beginPath();
      ctx.roundRect(left, top, w, h, 3);
      ctx.fill();
      ctx.stroke();
      ctx.fillStyle = bold ? "#fff" : fill;
      ctx.fillText(name, cx, cy + 0.6);
      return true;
    }
    const focusCity = cityName(chosen ?? "");
    for (const p of points.filter(visible).sort((a, b) => rank(b) - rank(a))) {
      if (labels.length >= limit && large) break;
      if ((dim && !must(p)) || (large && !filtered && !must(p) && z < 1.38 && !p.node.lead)) continue;
      const dy = p.r + 16;
      const city = cityName(p.id);
      let name = city && city === focusCity && p.id !== chosen ? roleName(p.id) : serviceName(p.id);
      if (!city && p.id.length > 25) name = p.id.slice(0, 22) + "…";
      ctx.font = city ? "600 12px " + sans : "590 11px Menlo, monospace";
      // Name repeated groups only when every service has that exact prefix.
      const cluster = origins[p.node.group];
      const prefix = /^([a-z]{3})_/.exec(p.id);
      if (overview && city && cluster.n > 2 && cluster.points.every((q) => cityName(q.id) === city)) {
        name = city;
        ctx.font = "600 13px " + sans;
      } else if (
        !dim &&
        z < 1.38 &&
        prefix &&
        cluster.n > 2 &&
        cluster.points.every((q) => q.id.startsWith(prefix[0]))
      )
        name = prefix[1].toUpperCase();
      if (!dim && p.node.tree && z < 1.38 && width > 610) {
        if (badge(name, p.x - 7, p.y - 25, ink, false, p)) continue;
      }
      if (!dim && large && z < 1.38 && !compact && !filtered) {
        const half = ctx.measureText(name).width / 2 + 6;
        let best = 1e6,
          target;
        for (let j = 0; j < 12; j++) {
          const theta = (j * tau) / 12;
          const hx = Math.cos(theta),
            hy = Math.sin(theta);
          for (let d = 26; d < 165; d += 8) {
            const x = p.x + hx * d,
              y = p.y + hy * d;
            if (
              x - half < 8 ||
              y < 20 ||
              y > height - 15 ||
              x + half > width - 8 ||
              (y > height - 52 && (x < 245 || x > width - 205))
            )
              continue;
            if (occupied.some((r) => Math.abs(r.x - x) < r.w / 2 + half + 8 && Math.abs(r.y - y) < 26))
              continue;
            const score = d + 20 * Math.abs(hx * hy) + 8 * (hy < 0);
            if (score >= best) break;
            if (points.some((q) => Math.abs(q.x - x) < q.r + half + 4 && Math.abs(q.y - y) < q.r + 14))
              continue;
            target = { x, y };
            best = score;
            break;
          }
        }
        if (target) {
          const { x, y } = target;
          ctx.beginPath();
          ctx.moveTo(p.x, p.y);
          ctx.lineTo(x, y);
          ctx.strokeStyle = color(p.node) + "80";
          ctx.lineWidth = 0.8;
          ctx.stroke();
          badge(name, x, y, ink, false, p);
          continue;
        }
      }
      const dx = ctx.measureText(name).width / 2 + dy;
      if (p.node.tree && !p.node.in.length && dim && p.id !== chosen) {
        badge(name, p.x - dx, p.y, ink, false, p);
        continue;
      }
      for (const [x, y] of [
        [0, dy],
        [0, -dy],
        [dx, 0],
        [-dx, 0],
      ]) {
        if (badge(name, p.x + x, p.y + y, ink, p.id === chosen || p.id === data.destination, p)) break;
      }
    }
    if ((path || data.nodes.length < 22 || selected) && observed)
      for (const l of painted) {
        if ((selected && l.edge !== selected) || (through && !through.has(l.edge))) continue;
        const at = cubic(l, 0.5);
        badge(number(l.edge.calls), at.x, at.y, ink, false);
      }
    flow?.layout({ points, lines, hot, dim, path, labels, z, chosen, actor, selected });
    $("#net-fit").textContent = Math.round(100 * z) + "%";
  }
  function highlights(nodes) {
    const links = new Set();
    for (let i = 1; i < nodes.length; i++) {
      const link = data.edges.find((e) => e.source === nodes[i - 1] && e.target === nodes[i]);
      if (link) links.add(link);
    }
    return links;
  }
  function invalidate() {
    if (!frame) frame = requestAnimationFrame(draw);
  }
  function hit(p, touch) {
    // A group label moves closer to its node when highlighted. Retain the
    // original hit target while the pointer remains over the label.
    const inside = (l) => p.x >= l.left && p.x <= l.left + l.w && p.y >= l.top && p.y <= l.top + l.h;
    if (anchor && inside(anchor)) return anchor.point;
    anchor = labels.find(inside);
    if (anchor) return anchor.point;
    let closest,
      dist = Infinity;
    for (const n of points) {
      const d = distance(p, n);
      if (d < dist && d < Math.max(n.r + 4, touch ? 17 : 8)) {
        closest = n;
        dist = d;
      }
    }
    if (closest) return closest;
    dist = touch ? 9 : 4;
    // Cull by the cubic hull before sampling a small section of each curve.
    for (const l of lines) {
      const { a, b, c, d } = l;
      if (
        p.x < Math.min(a.x, b.x, c.x, d.x) - dist ||
        p.x > Math.max(a.x, b.x, c.x, d.x) + dist ||
        p.y < Math.min(a.y, b.y, c.y, d.y) - dist ||
        p.y > Math.max(a.y, b.y, c.y, d.y) + dist
      )
        continue;
      const steps = Math.max(16, Math.ceil(distance(a, b) / 5));
      for (let i = 1; i < steps; i++) {
        const delta = distance(p, cubic(l, i / steps));
        if (delta < dist) {
          dist = delta;
          closest = l;
        }
      }
    }
    return closest;
  }
  function local(e) {
    const box = canvas.getBoundingClientRect();
    return { x: e.clientX - box.left, y: e.clientY - box.top };
  }
  function clear() {
    anchor = null;
    if (hover) {
      hover = null;
      invalidate();
    }
    tip.hidden = true;
    canvas.style.cursor = "grab";
  }
  function tooltip(p, match) {
    if (following) {
      canvas.style.cursor = match ? "pointer" : "grab";
      return;
    }
    if (!match) return clear();
    if (match.id !== hover?.id || match.edge !== hover?.edge) {
      hover = { ...match, hitRegion: p };
      canvas.style.cursor = "pointer";
      const n = match.node,
        e = match.edge;
      const city = cityName(n?.id ?? e.source);
      tip.style.fontFamily = city ? sans : "";
      tip.textContent = n
        ? [
            serviceName(n.id),
            number(n.in.length) + " callers   ·   " + number(n.out.length) + " callees",
            data.observed
              ? number(n.calls) + " calls   ·   " + number(n.slow) + " ≥100 ms"
              : number(n.failed) + " failed operations",
          ].join("\n")
        : serviceName(e.source) +
          " → " +
          (city && cityName(e.target) === city ? roleName(e.target) : serviceName(e.target)) +
          "\n" +
          (data.observed
            ? number(e.calls) + " calls   ·   p99 " + number(e.p99) + " ms"
            : e.config.map((c) => c.protocol).join(", "));
      if (flow) {
        hover.base = tip.textContent.split("\n")[0];
        tip.textContent = hover.base + "\n" + flow.tip(n, e);
      }
      tip.hidden = false;
      invalidate();
    }
    tip.style.left =
      Math.max(4, p.x + tip.offsetWidth + 20 > width ? p.x - tip.offsetWidth - 14 : p.x + 14) + "px";
    tip.style.top = Math.min(height - tip.offsetHeight - 6, p.y + 16) + "px";
  }
  function zoom(factor, p = { x: width / 2, y: height / 2 - 13 }) {
    const last = camera.z;
    camera.z = extent(last * factor, 0.6, 24);
    const d = (1 / last - 1 / camera.z) / scale;
    camera.x += ((p.x - width / 2) * d) / spread;
    camera.y += (p.y - height / 2 + 13) * d;
    clear();
    invalidate();
  }
  canvas.onwheel = (e) => {
    e.preventDefault();
    zoom(Math.exp(extent(-e.deltaY * (e.ctrlKey ? 0.012 : 0.002), -0.45, 0.45)), local(e));
  };
  canvas.onpointerdown = (e) => {
    if (e.button !== 0) return;
    const p = local(e);
    fingers.set(e.pointerId, p);
    canvas.setPointerCapture(e.pointerId);
    drag = {
      p,
      start: p,
      moved: fingers.size > 1,
      hit: hover?.hitRegion && distance(p, hover.hitRegion) < 2 ? hover : hit(p, e.pointerType === "touch"),
    };
    clear();
    canvas.style.cursor = "grabbing";
  };
  canvas.onpointermove = (e) => {
    const p = local(e);
    if (!drag && hover?.hitRegion && distance(p, hover.hitRegion) < 2) return;
    if (!drag) {
      if (e.pointerType !== "touch") tooltip(p, hit(p, false));
      return;
    }
    if (!fingers.has(e.pointerId)) return;
    const prior = fingers.get(e.pointerId);
    fingers.set(e.pointerId, p);
    if (fingers.size > 1) {
      const other = [...fingers.values()].find((x) => x !== p);
      zoom(distance(other, p) / Math.max(1, distance(other, prior)), {
        x: (p.x + other.x) / 2,
        y: (p.y + other.y) / 2,
      });
    } else if (drag.moved || distance(p, drag.start) > 4) {
      drag.moved = true;
      camera.x -= (p.x - drag.p.x) / (scale * camera.z * spread);
      camera.y -= (p.y - drag.p.y) / (scale * camera.z);
      drag.p = p;
      invalidate();
    }
  };
  canvas.onpointerup = canvas.onpointercancel = (e) => {
    const click = drag && !drag.moved && e.type === "pointerup" && drag.hit;
    fingers.delete(e.pointerId);
    drag = fingers.size ? { p: fingers.values().next().value, moved: true } : null;
    clear();
    if (click) {
      select(click.id ?? click.edge, click.operation ?? click.edge?.operation);
    }
  };
  canvas.onpointerleave = () => {
    if (!drag) clear();
  };
  $("#net-less").onclick = () => zoom(1 / 1.45);
  $("#net-more").onclick = () => zoom(1.45);
  function reset() {
    Object.assign(camera, fit());
    invalidate();
  }
  $("#net-fit").onclick = reset;
  canvas.onkeydown = (e) => {
    if (following && ["ArrowLeft", "ArrowRight"].includes(e.key)) return;
    if (["=", "+"].includes(e.key)) zoom(1.45);
    else if (e.key === "-") zoom(1 / 1.45);
    else if (e.key === "0") reset();
    else if (e.key.startsWith("Arrow")) {
      const step = 65 / (camera.z * scale);
      camera.x += (step / spread) * ((e.key === "ArrowRight") - (e.key === "ArrowLeft"));
      camera.y += step * ((e.key === "ArrowDown") - (e.key === "ArrowUp"));
      invalidate();
    } else return;
    e.preventDefault();
  };
  const observer = new ResizeObserver(size);
  observer.observe(canvas);
  size();
  return {
    follow(trace, selectedId, tick, model) {
      if (following?.trace !== trace) {
        previous ??= { data, camera };
        clear();
        drag = null;
        fingers.clear();
        flow?.suspend();
        following = projectRequest(trace, model);
        data = model;
        camera = fit();
      }
      following.selectedId = String(selectedId);
      following.tick = tick ?? trace.end;
      anchor = null;
      invalidate();
    },
    unfollow() {
      if (!following) return;
      clear();
      drag = null;
      fingers.clear();
      ({ data, camera } = previous);
      previous = following = null;
      if (data) fit();
      invalidate();
    },
    show(model, state, center) {
      if (following) return;
      data = model;
      camera = state;
      clear();
      const initial = fit();
      if (!camera.z) Object.assign(camera, initial);
      if (center && !model.path && model.nodes.length > 80 && camera.inspected !== center) {
        const root = model.nodes.find((n) => n.id === center);
        const neighbors = root?.tree
          ? model.nodes.filter((n) => n.group === root.group)
          : model.nodes.filter(
              (n) =>
                n.id === center ||
                n.in.some((e) => e.source === center) ||
                n.out.some((e) => e.target === center),
            );
        const xs = neighbors.map((n) => n.x),
          ys = neighbors.map((n) => n.y);
        if (xs.length > 1) {
          const dx = Math.max(...xs) - Math.min(...xs),
            dy = Math.max(...ys) - Math.min(...ys);
          const z = extent(
            Math.min(
              (width - (root?.tree && width > 620 ? 255 : 130)) / Math.max(1, dx * scale * spread),
              (height - 138) / Math.max(1, dy * scale),
            ),
            1,
            10,
          );
          Object.assign(camera, {
            x: (Math.min(...xs) + Math.max(...xs)) / 2,
            y: (Math.min(...ys) + Math.max(...ys)) / 2,
            z,
            inspected: center,
          });
          invalidate();
          return;
        }
      }
      if (center) {
        const n = model.nodes.find((n) => n.id === center);
        if (
          n &&
          (Math.abs(camera.x - n.x) * spread * scale * camera.z > width * 0.42 ||
            Math.abs(camera.y - n.y) * scale * camera.z > height * 0.41)
        ) {
          camera.x = n.x;
          camera.y = n.y;
        }
      }
      invalidate();
    },
    highlight(nodes) {
      if (following) return;
      data.chain = highlights(nodes);
      invalidate();
    },
    peek(item) {
      if (following) return;
      if (!item) {
        clear();
        return;
      }
      hover = Array.isArray(item)
        ? { chain: highlights(item) }
        : typeof item === "string"
          ? { id: item }
          : { edge: item };
      invalidate();
    },
    showTime(tracks, bin, playing, layer) {
      flow?.show(tracks, bin, playing, layer);
      if (hover?.base) tip.textContent = hover.base + "\n" + flow.tip(hover.node, hover.edge);
    },
    close() {
      flow?.stop();
      observer.disconnect();
      cancelAnimationFrame(frame);
    },
  };
}
