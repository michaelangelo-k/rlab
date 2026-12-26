import { cityName, roleName, serviceName, operationName, routeName } from "./display.js";

const sans = '-apple-system, BlinkMacSystemFont, "Segoe UI", Arial, sans-serif';

// Lay out the verified operation forest. Repeated calls to a service keep
// separate positions. Unlinked operations start new trees, never new edges.
function layout(trace) {
  const nodes = trace.hops.map((hop, index) => ({ hop, index, col: 0, children: [] }));
  const byId = new Map(nodes.map((n) => [n.hop.id, n]));
  for (const edge of trace.edges) {
    const child = byId.get(edge.operation);
    child.parent = byId.get(edge.parent);
    child.parent.children.push(child);
  }
  // Iterative traversal also handles a very deep recorded chain.
  const stack = nodes.filter((n) => !n.parent).reverse();
  let rows = 0,
    cols = 1;
  while (stack.length) {
    const node = stack.pop();
    if (node.parent) node.col = node.parent.col + 1;
    cols = Math.max(cols, node.col + 1);
    if (!node.children.length) node.row = rows++;
    for (let i = node.children.length - 1; i >= 0; i--) stack.push(node.children[i]);
  }
  // Parents have smaller serials than their children.
  for (let i = nodes.length - 1; i >= 0; i--) {
    const n = nodes[i];
    if (n.children.length) n.row = (n.children[0].row + n.children.at(-1).row) / 2;
  }
  return { nodes, byId, rows, cols };
}

const ink = "#1e293b",
  muted = "#53657c",
  indigo = "#5450be",
  red = "#c33b33",
  teal = "#087d73";
const successful = new Set(["2xx", "3xx", "ok"]);
const demoOutcomes = { downstream: "Propagated", acquire_timeout: "No connection" };
const cap = (n, lo, hi) => Math.max(lo, Math.min(hi, n));

function stateAt({ hop: h, named }, time) {
  if (time != null && h.start != null && time < h.start)
    return { text: "Pending", color: muted, pending: true };
  if (h.end == null) return { text: "No outcome", color: muted };
  if (time != null && time < h.end) {
    if (h.start == null) return { text: "Unknown", color: muted };
    // This timeout can only fire while the original pool wait is still active.
    if (h.outcome === "acquire_timeout") return { text: "Waiting", color: "#925800", end: time };
    return { text: "Running", color: "#205bdd", end: time };
  }
  if (time != null && h.detached != null && h.detached <= time && (h.released == null || time < h.released))
    return { text: "Detached", color: "#925800", end: h.end };
  const kind = h.outcome;
  const text =
    (named && demoOutcomes[kind]) ||
    (kind === "ok" ? "OK" : kind.replaceAll("_", " ").replace(/^./, (c) => c.toUpperCase()));
  const color =
    kind === "cancelled" ? muted : successful.has(kind) ? teal : kind === "downstream" ? indigo : red;
  return { text, color, end: h.end, final: true };
}
function svg(parent, tag, attrs, text) {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  if (text != null) el.textContent = text;
  parent.append(el);
  return el;
}
function html(parent, tag, style) {
  const el = document.createElement(tag);
  Object.assign(el.style, style);
  parent.append(el);
  return el;
}

export function callTree(container, trace, select) {
  const { nodes, byId, rows, cols } = layout(trace);
  const firstCity = cityName(trace.hops[0]?.service ?? "");
  const city = firstCity && nodes.every((n) => cityName(n.hop.service ?? "") === firstCity) ? firstCity : "";
  const header =
    city &&
    html(container, "div", {
      position: "absolute",
      left: "18px",
      top: "13px",
      font: "600 14px " + sans,
      color: ink,
    });
  if (header) header.textContent = city;
  // Measure labels once. Keep the same column width throughout scrubbing,
  // even when an attempt first becomes visible in a long scrollable trace.
  const measured = new Set();
  let pen;
  let nameWidth = 0,
    actionWidth = 0;
  for (const n of nodes) {
    const { service, route } = n.hop;
    n.named = !!(city || cityName(service ?? ""));
    if (!n.named) {
      n.name = service ?? route;
      n.action = service ? route.slice(service.length + 1) : "";
      continue;
    }
    n.name = city ? roleName(service) : serviceName(service);
    n.action = operationName(route);
    if (measured.has(route)) continue;
    measured.add(route);
    pen ??= document.createElement("canvas").getContext("2d");
    pen.font = "600 16px " + sans;
    nameWidth = Math.max(nameWidth, pen.measureText(n.name).width);
    pen.font = "14px " + sans;
    actionWidth = Math.max(actionWidth, pen.measureText(n.action).width);
  }
  const demo = measured.size > 0;
  const minimum = Math.max((nameWidth * 13) / 16, (actionWidth * 12) / 14);
  const column = demo ? Math.max(112, Math.ceil(minimum) + 18) : 134;
  const viewport = html(container, "div", {
    position: "absolute",
    inset: city ? "34px 0 0" : "0",
    overflow: "auto",
    overscrollBehavior: "contain",
    userSelect: "none",
    cursor: "grab",
    outlineOffset: "-3px",
  });
  viewport.tabIndex = 0;
  viewport.setAttribute("role", "listbox");
  viewport.setAttribute(
    "aria-label",
    "Request operations. Left and right step by start time. Up selects the caller. Down selects a child.",
  );
  const paper = html(viewport, "div", { position: "relative" });
  const canvas = svg(paper, "svg", {
    "font-family": "Menlo, ui-monospace, monospace",
    "text-anchor": "middle",
  });
  Object.assign(canvas.style, { position: "sticky", top: 0, left: 0, display: "block" });
  const tools = html(container, "div", {
    position: "absolute",
    right: "14px",
    bottom: "12px",
    display: "flex",
    background: "white",
    border: "1px solid #d5deea",
    borderRadius: "6px",
  });
  function button(label, text, fn) {
    const button = html(tools, "button", {
      height: "30px",
      minWidth: "34px",
      padding: "0 6px",
      fontSize: "14px",
    });
    button.type = "button";
    button.title = label;
    button.setAttribute("aria-label", label);
    button.textContent = text;
    button.onclick = fn;
    return button;
  }
  button("Zoom out of call tree", "−", () => zoomBy(0.8));
  const fit = button("Fit call tree", "100%", () => {
    auto = true;
    size();
  });
  fit.style.font = "12px Menlo,monospace";
  button("Zoom into call tree", "+", () => zoomBy(1.25));

  const cardHeight = demo ? 190 : 166,
    stepY = cardHeight + 12;
  let stepX,
    cardWidth,
    columns,
    nameSize,
    actionSize,
    zoom = 1,
    auto = true,
    width,
    height,
    left,
    top,
    frame = 0,
    drag,
    selected = nodes[0],
    time = null;

  function size() {
    width = viewport.clientWidth;
    height = viewport.clientHeight;
    if (!width || !height) return;
    // Fit an integral number of stations when the state inspector opens.
    // Only the operation stepper or a manual pan changes the first column.
    columns = demo ? cap(Math.floor((width - 12) / column), 1, cols) : cols;
    stepX = cap((width - (demo ? 12 : 28)) / columns, column, 296);
    cardWidth = Math.min(stepX - (demo ? 8 : 16), 210);
    nameSize = Math.min(16, Math.floor((16 * (cardWidth - 8)) / nameWidth));
    actionSize = Math.min(14, Math.floor((14 * (cardWidth - 8)) / actionWidth));
    if (auto)
      zoom = demo ? 1 : cap(Math.min((width - 12) / (stepX * cols), (height - 42) / (stepY * rows)), 0.76, 1);
    const w = Math.ceil(Math.max(width, stepX * cols * zoom + 12));
    const h = Math.ceil(Math.max(height, stepY * rows * zoom + 42));
    left = (w - (cols - 1) * stepX * zoom) / 2;
    top = (h - 34 - (rows - 1) * stepY * zoom) / 2;
    paper.style.width = w + "px";
    paper.style.height = h + "px";
    canvas.setAttribute("width", width);
    canvas.setAttribute("height", height);
    fit.textContent = Math.round(zoom * 100) + "%";
    reveal();
  }
  function zoomBy(factor) {
    auto = false;
    zoom = cap(zoom * factor, 0.65, 2.4);
    size();
  }
  function reveal() {
    if (!selected || !width || !height) return;
    const x = left + selected.col * stepX * zoom,
      y = top + selected.row * stepY * zoom;
    const dx = Math.min(width / 2, (stepX * zoom) / 2),
      dy = Math.min((height - 34) / 2, (stepY * zoom) / 2);
    if (auto && demo && columns < cols) {
      const first = cap(Math.round(viewport.scrollLeft / stepX), selected.col - columns + 1, selected.col);
      viewport.scrollLeft = Math.round(first * stepX);
    } else viewport.scrollLeft = cap(viewport.scrollLeft, x + dx - width, x - dx);
    viewport.scrollTop = cap(viewport.scrollTop, y + dy + 34 - height, y - dy);
    queue();
  }
  function queue() {
    if (!frame) frame = requestAnimationFrame(draw);
  }

  function draw() {
    frame = 0;
    const offsetX = left - viewport.scrollLeft,
      offsetY = top - viewport.scrollTop;
    const group = svg(document.createDocumentFragment(), "g", {
      transform: "translate(" + offsetX + " " + offsetY + ") scale(" + zoom + ")",
    });
    if (selected)
      svg(group, "rect", {
        x: selected.col * stepX - cardWidth / 2,
        y: selected.row * stepY - cardHeight / 2,
        width: cardWidth,
        height: cardHeight,
        rx: 9,
        fill: "#fff",
        stroke: stateAt(selected, time).color + "77",
      });
    const visible = [];
    for (const n of nodes) {
      const x = n.col * stepX,
        y = n.row * stepY;
      const vx = x * zoom + offsetX,
        vy = y * zoom + offsetY;
      if (vx < -stepX * zoom || vx > width + stepX * zoom || vy < -stepY * zoom || vy > height + stepY * zoom)
        continue;
      n.state = stateAt(n, time);
      if (n.parent) link(group, n, x, y);
      visible.push(n);
    }
    for (const n of visible) station(group, n);
    canvas.replaceChildren(group);
    if (visible.includes(selected)) viewport.setAttribute("aria-activedescendant", "op-" + selected.hop.id);
    else viewport.removeAttribute("aria-activedescendant");
  }

  function link(group, n, x, y) {
    const py = n.parent.row * stepY,
      mid = x - stepX / 2;
    const hot = n === selected || n.parent === selected;
    const color = hot ? n.state.color : "#8c9db8";
    const line = svg(group, "g", {
      "data-parent-link": n.hop.id,
      opacity: n.state.pending ? 0.65 : 1,
    });
    const bend = Math.sign(y - py) * Math.min(8, Math.abs(y - py) / 2);
    const elbow = bend
      ? ` H${mid - 8} Q${mid} ${py} ${mid} ${py + bend} V${y - bend} Q${mid} ${y} ${mid + 8} ${y}`
      : "";
    svg(line, "path", {
      d: `M${x - stepX + 19} ${py}${elbow} H${x - 23}`,
      stroke: color,
      "stroke-width": hot ? 2 : 1.3,
      "stroke-dasharray": n.state.pending ? "5 4" : "none",
      fill: "none",
    });
    svg(line, "path", { d: "M" + (x - 26) + " " + (y - 4) + " l8 4 -8 4z", fill: color });
  }

  function station(group, n) {
    const h = n.hop,
      active = n === selected,
      { color, end, text: outcome, pending, final } = n.state;
    const elapsed = end != null && h.start != null ? end - h.start + " ms" : "—";
    const label =
      "#" +
      h.id +
      " · " +
      (n.named ? routeName(h.route) : h.route) +
      " · " +
      outcome +
      " · " +
      elapsed +
      (h.retry ? " · retry " + (h.attempt ?? "") : "");
    const g = svg(group, "g", {
      id: "op-" + h.id,
      role: "option",
      "aria-label": label,
      "aria-selected": active,
      "aria-posinset": n.index + 1,
      "aria-setsize": nodes.length,
      "data-hop": h.id,
      cursor: "pointer",
      transform: "translate(" + n.col * stepX + " " + n.row * stepY + ")",
    });
    const exact = [n.named && h.route, final && h.outcome].filter(Boolean).join(" · ");
    svg(g, "title", {}, exact ? label + "\n" + exact : label);
    svg(g, "rect", {
      x: -cardWidth / 2,
      y: -cardHeight / 2,
      width: cardWidth,
      height: cardHeight,
      fill: "transparent",
    });
    const text = (s, y, size, fill, weight = 450, numeric = false) => {
      if (n.named && !numeric) {
        svg(g, "text", { y, "font-family": sans, "font-size": size, fill, "font-weight": weight }, s);
        return;
      }
      if (size === 12 && s.length * 0.61 * size > cardWidth - 6) size = 11;
      const max = Math.floor((cardWidth - 6) / (0.61 * size));
      svg(
        g,
        "text",
        { y, "font-size": size, fill, "font-weight": weight },
        s.length > max ? s.slice(0, max - 1) + "…" : s,
      );
    };
    text("#" + h.id, n.named ? -74 : -62, n.named ? 12 : 11, muted, 450, true);
    text(n.name, n.named ? -51 : -44, n.named ? nameSize : 12, pending ? muted : ink, 600);
    text(n.action, n.named ? -31 : -28, n.named ? actionSize : 11, muted);
    if (active) svg(g, "circle", { r: 19, fill: "#fff", stroke: color, "stroke-width": 1.5 });
    svg(g, "circle", { r: 15, fill: active ? color : "white", stroke: color, "stroke-width": 2 });
    const number = String(n.index + 1);
    const size = Math.min(12, 40 / number.length);
    text(number, size * 0.35, size, active ? "white" : color, 600, true);
    text(outcome, n.named ? 39 : 35, n.named ? (cardWidth >= 122 ? 14 : 13) : 12, color, 550);
    text(
      elapsed + (h.retry ? " · retry " + (h.attempt ?? "") : ""),
      n.named ? 59 : 53,
      n.named ? 13 : 11,
      ink,
    );
    const span = trace.end - trace.start,
      track = cardWidth - 24,
      baseline = n.named ? 76 : 68;
    const at = (t) => (span ? track * ((t - trace.start) / span - 0.5) : 0);
    svg(g, "rect", { x: -track / 2, y: baseline - 2, width: track, height: 4, rx: 2, fill: "#e2e8f0" });
    if (h.start != null && end != null)
      svg(g, "rect", {
        x: at(h.start),
        y: baseline - 2,
        width: Math.max(2, at(end) - at(h.start)),
        height: 4,
        rx: 2,
        fill: color,
      });
    if (h.detached != null && h.released != null && (time == null || h.detached <= time))
      svg(g, "path", {
        d: `M${at(h.detached)} ${baseline} H${at(Math.min(h.released, time ?? h.released))}`,
        stroke: muted,
        "stroke-width": 2,
        "stroke-dasharray": "3 2",
      });
    if (time != null && time >= trace.start && time <= trace.end)
      svg(g, "path", { d: `M${at(time)} ${baseline - 5} v10`, stroke: ink, "stroke-width": 1.5 });
  }

  function mark(id, tick = null) {
    selected = byId.get(String(id)) ?? selected;
    time = tick;
    reveal();
  }
  function choose(node) {
    if (!node) return;
    mark(node.hop.id, time);
    select(node.hop.id);
  }
  viewport.onkeydown = (e) => {
    if (e.altKey || e.ctrlKey || e.metaKey || !selected) return;
    const i = selected.index;
    const targets = {
      ArrowLeft: nodes[i - 1],
      ArrowRight: nodes[i + 1],
      ArrowUp: selected.parent,
      ArrowDown: selected.children[0],
      Home: nodes[0],
      End: nodes.at(-1),
      Enter: selected,
      " ": selected,
    };
    if (Object.hasOwn(targets, e.key)) choose(targets[e.key]);
    else if (e.key === "+" || e.key === "=") zoomBy(1.25);
    else if (e.key === "-") zoomBy(0.8);
    else if (e.key === "0") fit.click();
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
  viewport.onclick = (e) => {
    if (drag?.moved) return;
    const id = e.target.closest("[data-hop]")?.dataset.hop;
    if (id) choose(byId.get(id));
  };
  viewport.onpointerdown = (e) => {
    if (e.button !== 0 || e.pointerType === "touch") {
      drag = null;
      return;
    }
    drag = { x: e.clientX, y: e.clientY, left: viewport.scrollLeft, top: viewport.scrollTop };
  };
  viewport.onpointermove = (e) => {
    if (!drag || !(e.buttons & 1)) return;
    const dx = e.clientX - drag.x,
      dy = e.clientY - drag.y;
    if (!drag.moved && Math.hypot(dx, dy) < 4) return;
    drag.moved = true;
    viewport.setPointerCapture(e.pointerId);
    viewport.scrollLeft = drag.left - dx;
    viewport.scrollTop = drag.top - dy;
  };
  viewport.onscroll = queue;
  const observer = new ResizeObserver(size);
  observer.observe(viewport);
  size();
  return {
    mark,
    stop() {
      observer.disconnect();
      cancelAnimationFrame(frame);
      if (header) header.remove();
      viewport.remove();
      tools.remove();
    },
  };
}
