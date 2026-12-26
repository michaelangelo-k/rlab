import { cityName, roleName, serviceName } from "./display.js";
// Device ids are indices in scene.actors, even in a filtered view. Resolve names
// before laying out columns. Edits can temporarily leave a target ambiguous.
function links(actors) {
  const ids = new Map();
  actors.forEach(({ name }, i) => {
    if (name) ids.set(name, ids.has(name) ? undefined : i);
  });
  const result = [];
  actors.forEach((actor, source) => {
    for (const connection of actor.connections ?? []) {
      const target = ids.get(connection.target);
      if (target !== undefined)
        result.push({ source, target, protocol: connection.protocol || "Unspecified protocol" });
    }
  });
  return result;
}

function capacity(actor) {
  const count = actor.replicas ?? "1";
  const replicas = typeof count === "object" ? `${count.min}–${count.max}` : count;
  if (actor.type === "postgres" && replicas === "1" && actor.max_connections)
    return actor.max_connections === "1" ? "1 session max" : `${actor.max_connections} sessions max`;
  return replicas === "1" ? "1 replica" : `${replicas} replicas`;
}

// Topological layers keep callers to the left of dependencies. A cycle has no
// next root, so begin a new layer with one unresolved actor and keep its back edge.
function layers(ids, wires) {
  const next = new Map(ids.map((id) => [id, []]));
  const pending = new Map(ids.map((id) => [id, 0]));
  for (const { source, target } of wires) {
    if (source !== target) {
      next.get(source).push(target);
      pending.set(target, pending.get(target) + 1);
    }
  }
  const result = [];
  let queue = ids.filter((id) => !pending.get(id));
  while (pending.size) {
    if (!queue.length) queue.push(pending.keys().next().value);
    result.push(queue);
    const layer = queue;
    queue = [];
    for (const id of layer) pending.delete(id);
    for (const id of layer) {
      for (const target of next.get(id)) {
        if (!pending.has(target)) continue;
        pending.set(target, pending.get(target) - 1);
        if (!pending.get(target)) queue.push(target);
      }
    }
  }
  return result;
}

export const ms = (s) => {
  const m = /^(\d+)(ms|s|m)$/.exec(s);
  return m ? Number(m[1]) * { ms: 1, s: 1000, m: 60000 }[m[2]] : 0;
};

// Sum simultaneous fixed-rate windows at their exact change points. Keep
// variable rates and incomplete drafts out of the deterministic projection.
function offered(streams, duration) {
  const changes = new Map();
  for (const stream of streams) {
    if (typeof stream.rps === "object") return { note: "Variable rate", steps: [], peak: 0 };
    const raw = stream.start ?? "0ms", start = ms(raw);
    const stop = stream.duration == null ? duration : start + ms(stream.duration);
    const rate = Number(stream.rps);
    if (!/^\d+(ms|s|m)$/.test(raw) || stop <= start || stop > duration ||
        !/^\d+$/.test(stream.rps) || rate < 1 || rate > 1_000_000)
      return { note: "Check traffic", steps: [], peak: 0 };
    changes.set(start, (changes.get(start) || 0) + rate);
    changes.set(stop, (changes.get(stop) || 0) - rate);
  }
  const steps = [];
  let peak = 0, rate = 0;
  for (const [at, delta] of [...changes].sort(([a],[b]) => a - b)) {
    rate += delta;
    peak = Math.max(peak, rate);
    steps.push({ at, rate });
  }
  return { steps, peak, note: streams.length ? "" : "No direct traffic" };
}

export function mapDraft(scene, list, scenario, checks) {
  const display = (v) => /^\d{1,15}$/.test(v) ? Number(v).toLocaleString("en-US") : v || "—";
  for (const device of scene.devices) {
    const a = list[device.id];
    device.workers = display(a.workers);
    device.copies = typeof a.replicas === "object"
      ? display(a.replicas.min) + "–" + display(a.replicas.max) : display(a.replicas ?? "1");
    device.operations = (a.routes ?? a.operations ?? []).length;
  }
  scene.demand = null;
  if (scene.total < 64 || scene.devices.length !== 1 || scene.wires.length) return scene;
  const actor = list[scene.devices[0].id];
  const duration = ms(scenario?.duration);
  const length = Number.isSafeInteger(duration) && duration <= 86_400_000 ? duration : 0;
  const aliases = new Map((scenario?.journeys ?? []).filter(j => j.alias).map(j => [j.alias,j.entry]));
  const traffic = new Map(), rules = new Map();
  for (const w of scenario?.workload ?? []) {
    const id = aliases.get(w.journey) ?? w.journey;
    if (!traffic.has(id)) traffic.set(id, []);
    traffic.get(id).push(w);
  }
  for (const check of checks) rules.set(check.target, (rules.get(check.target) || 0) + 1);
  const streams = [];
  const rows = (actor.routes ?? actor.operations ?? []).map((r) => {
    const name = r.endpoint_name || r.operation_name || "";
    const id = actor.name + "." + name;
    const direct = traffic.get(id) ?? [];
    streams.push(...direct);
    const local = "local_work_ms" in r, measured = "latency_ms" in r;
    const timing = local === measured ? "Check" : local ? "Local work" : "Measured";
    const input = local === measured ? null : (r.local_work_ms ?? r.latency_ms);
    const value = !input ? "—" : typeof input === "object" ? "Profile" : display(input) + " ms";
    return { name, timing, value, rules: rules.get(id) || 0, load: offered(direct, length) };
  });
  scene.demand = { rows, duration: length, scenario: scenario?.name || "No scenario",
    load: offered(streams, length) };
  return scene;
}

const port = 70;
function curve(x, y, end, stop) {
  const bend = Math.round((end - x) * 0.53);
  return `M${x} ${y}C${x + bend} ${y} ${end - bend} ${stop} ${end} ${stop}`;
}

function route(a, b, step, offset) {
  const x = a.x + port,
    end = b.x - port;
  if (b.x - a.x === step) return curve(x, a.y, end, b.y + offset);
  // Long runs, loops and returns use the gap above a row, clearing the labels.
  const from = a.x + 87,
    to = b.x - 87;
  const lane = a.y - 68,
    sign = Math.sign(to - from);
  const dy = Math.sign(b.y - lane);
  return `M${x} ${a.y}Q${from} ${a.y} ${from} ${a.y - 22}V${lane + 12}Q${from} ${lane} ${from + sign * 12} ${lane}H${to - sign * 12}Q${to} ${lane} ${to} ${lane + dy * 12}V${b.y - dy * 22}Q${to} ${b.y} ${end} ${b.y}`;
}

export function planMap(actors, selected, focus = false) {
  const edges = links(actors);
  const active = (wire) => wire.source === selected || wire.target === selected;
  const visible = new Set([selected]);
  for (const wire of edges) {
    if (active(wire)) visible.add(wire.source).add(wire.target);
  }
  const local = focus && !!actors[selected];
  const ids = actors.map((_, i) => i).filter((i) => !local || visible.has(i));
  const wires = edges.filter((wire) => !local || active(wire));
  // Fit every actor in an addressable cell, including isolated services.
  // A deep chain would otherwise force the whole scene onto one scanline.
  const packed = !local && actors.length >= 64;
  const limit = packed
    ? Math.ceil(Math.sqrt(ids.length * 0.8))
    : wires.length
      ? Math.max(5, Math.ceil(Math.sqrt(ids.length)))
      : Math.ceil(Math.sqrt(ids.length));
  const columns = [];
  for (const layer of packed ? [ids] : layers(ids, wires)) {
    const rows = Math.ceil(layer.length / Math.ceil(layer.length / limit));
    for (let i = 0; i < layer.length; i += rows) columns.push(layer.slice(i, i + rows));
  }
  const step = packed ? 194 : columns.length === 2 ? 320 : 260;
  const height = Math.max(1, ...columns.map((column) => column.length));
  const rowHeight = packed ? 146 : height > 2 && columns.length <= 3 ? 124 : 148;
  const devices = columns.flatMap((column, i) =>
    column.map((id, j) => {
      const actor = actors[id],
        name = actor.name || "Unnamed";
      const label = cityName(name) && !packed ? roleName(name) : serviceName(name);
      const letters = Array.from(label);
      const offset = (height - column.length) / 2;
      return {
        id,
        name: serviceName(name),
        label: cityName(name) ? label : letters.length > 18 ? letters.slice(0, 17).join("") + "…" : name,
        selected: selected === id,
        note: capacity(actor),
        database: actor.type === "postgres",
        x: 104 + i * step,
        y: 80 + rowHeight * (j + (columns.length > 3 ? Math.floor(offset) : offset)),
      };
    }),
  );
  const byId = new Map(devices.map((device) => [device.id, device]));
  const inputs = new Map(ids.map((id) => [id, []]));
  for (const { source, target } of wires) inputs.get(target).push(byId.get(source));
  for (const list of inputs.values()) list.sort((a, b) => a.y - b.y);
  for (const wire of wires) {
    const peers = inputs.get(wire.target),
      from = byId.get(wire.source);
    const offset = (peers.indexOf(from) - (peers.length - 1) / 2) * Math.min(20, 33 / peers.length);
    wire.path = route(from, byId.get(wire.target), step, Math.round(offset));
    wire.active = active(wire);
  }
  return { devices, wires, total: actors.length, packed };
}

// Count distinct actors, including a peer that both calls and is called.
export function neighborhood({ wires }, id) {
  const callers = new Set(),
    targets = new Set();
  for (const { source, target } of wires) {
    if (source === id) targets.add(target);
    if (target === id) callers.add(source);
  }
  return { callers, targets };
}

// Arrow keys move one column at a time, even across staggered layers.
export function adjacent(devices, id, key) {
  const origin = devices.find((d) => d.id === id);
  const horizontal = key === "ArrowLeft" || key === "ArrowRight";
  const sign = key === "ArrowLeft" || key === "ArrowUp" ? -1 : 1;
  let best = id,
    distance = Infinity,
    offset = Infinity;
  for (const d of devices) {
    const dx = d.x - origin.x,
      dy = d.y - origin.y;
    const forward = sign * (horizontal ? dx : dy);
    const side = Math.abs(horizontal ? dy : dx);
    if (forward <= 0 || (!horizontal && side)) continue;
    if (forward < distance || (forward === distance && side < offset)) {
      best = d.id;
      distance = forward;
      offset = side;
    }
  }
  return best;
}

let sheet;
function mapStyles() {
  if (sheet) return;
  sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    .atlas {position:relative;width:100%;height:100%;overflow:hidden;background:#f7f7f4;color:#363644;container-type:inline-size}
    .atlas .atlas-plane {display:block;width:100%;height:100%;cursor:grab;touch-action:none;user-select:none;-webkit-user-select:none}
    .atlas [data-node] {cursor:pointer;outline:none}
    .atlas .wire,.atlas .atlas-drag {fill:none;stroke:#a6a8c9;stroke-width:1.55}
    .atlas .wire.active,.atlas .wire.hot {stroke:#6f73dc;stroke-width:1.9}
    .atlas .atlas-drag {stroke:#5153df;stroke-width:2.5;stroke-dasharray:6 4}
    .atlas [data-port] {cursor:crosshair;outline:none}
    .atlas [data-port] path {opacity:0;pointer-events:none}
    .atlas [data-port]:is(:focus-visible,:hover) circle+circle {r:8px;stroke:#5153df}
    .atlas [data-port]:is(:focus-visible,:hover) path {opacity:1}
    .atlas .atlas-plane.connecting,.atlas .atlas-plane.connecting * {cursor:crosshair}
    .atlas .atlas-plane.panning,.atlas .atlas-plane.panning * {cursor:grabbing}
    .atlas .atlas-plane.overview text {display:none}
    .atlas .overview [data-port] {display:none}
    .atlas .overview .wire {stroke-width:3;opacity:.46}
    .atlas .overview .wire:is(.active,.hot) {opacity:1;stroke:#5148ce;vector-effect:non-scaling-stroke;stroke-width:1.75}
    .atlas .overview [data-node]:not([aria-pressed=true],.near,:hover,:focus-visible) {opacity:.55}
    .atlas .atlas-label {position:absolute;top:0;left:0;pointer-events:none;max-width:min(220px,70%);text-overflow:ellipsis;overflow:hidden;white-space:nowrap;font-size:12px;line-height:20px;padding:0 7px;border-radius:4px;background:#3832b3;color:white}
    .atlas .atlas-tools {position:absolute;bottom:15px;left:15px;display:flex;align-items:center;width:max-content;white-space:nowrap;padding:3px;background:#fff;border-radius:10px;border:1px solid #dedfe4;box-shadow:0 2px 6px #28294209}
    .atlas .atlas-tools button {border:0;box-shadow:none;padding:0 9px;background:transparent;height:30px;font:inherit;font-weight:500;font-size:12px;color:#424454;display:flex;align-items:center;justify-content:center;gap:6px;border-radius:6px;cursor:pointer}
    .atlas .atlas-tools [data-camera=in],.atlas .atlas-tools [data-camera=out] {font-size:18px;width:30px}
    .atlas .atlas-tools [data-camera=reset] {font-variant-numeric:tabular-nums;width:50px}
    .atlas .atlas-tools [data-camera=fit] {margin-left:7px;position:relative}
    .atlas .atlas-tools [data-camera=fit]::before {content:"";position:absolute;left:-4px;height:16px;border-left:1px solid #e4e4eb}
    .atlas .atlas-tools button:hover {background:#f1f1f8;color:#5153df}
    .atlas .atlas-tools button:disabled {opacity:.4;cursor:default}
    .atlas .atlas-destination {position:absolute;left:15px;bottom:62px;width:min(254px,90%);padding:8px;font:inherit;color:#393b4e;background:white;border:1px solid #8788ee;border-radius:8px}
    .atlas .atlas-status {position:absolute;right:17px;bottom:24px;max-width:calc(100% - 300px);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-size:12px;line-height:20px;color:#535665;background:#f7f7f4e8;padding:0 4px;pointer-events:none;border-radius:4px}
    @container (max-width:665px) {
      .atlas .atlas-status {top:5px;bottom:auto;right:8px;font-size:11px;max-width:calc(100% - 16px)}
      .atlas .atlas-tools {left:50%;transform:translateX(-50%);bottom:8px}
    }
  `);
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
}

// Keep the camera in world coordinates, so resizing a panel doesn't displace
// the point under its center. Only the group transform changes during a gesture.
const cameras = new WeakMap();
export function mountMap(container, actors, selected, render, pick, connect) {
  mapStyles();
  const prior = cameras.get(container);
  prior?.observer?.disconnect();
  const same = prior?.actors === actors;
  const camera = same ? prior : { actors, local: actors.length > 9 && !!actors[selected] };
  cameras.set(container, camera);
  const scene = planMap(actors, selected, camera.local);
  const { devices, wires } = scene;
  const key = devices.map(({ id, x, y }) => [id, x, y].join(":")).join(",");
  const changed = camera.key !== key;
  camera.key = key;
  const saved = container.contains(document.activeElement) ? document.activeElement.dataset : {};
  container.innerHTML = render(15, scene);
  if (!devices.length) {
    cameras.delete(container);
    return;
  }
  const find = (selector) => container.querySelector(selector);
  const svg = find(".atlas-plane"),
    world = find(".atlas-world");
  const status = find(".atlas-status"),
    drag = find(".atlas-drag");
  const destination = find(".atlas-destination");
  const byId = new Map(devices.map((device) => [device.id, device]));
  const percentage = find("[data-camera=reset]");
  const { callers, targets } = neighborhood(scene, selected);
  const nodes = new Map(
    Array.from(svg.querySelectorAll("[data-node]"), (el) => [Number(el.dataset.node), el]),
  );
  for (const id of new Set([...callers, ...targets])) nodes.get(id)?.classList.add("near");
  // Shared wire lanes can otherwise paint over a selected connection.
  const firstDevice = nodes.values().next().value.parentNode;
  for (const wire of svg.querySelectorAll(".wire.active")) world.insertBefore(wire, firstDevice);
  const count = (n, label) => n + " " + label + (n === 1 ? "" : "s");
  const total = count(actors.length, "actor");
  const shown = devices.length < actors.length ? devices.length + " of " + total : total;
  const message = byId.has(selected)
    ? [byId.get(selected).name, count(callers.size, "caller"), count(targets.size, "target"), shown].join(
        " · ",
      )
    : shown;
  status.textContent = message;
  const label = document.createElement("span");
  label.className = "atlas-label";
  label.setAttribute("aria-hidden", "true");
  svg.after(label);
  let preview, overview, labelWidth;
  let width, height, fit;
  function orient() {
    const d = byId.get(preview) || byId.get(selected);
    label.hidden = !overview || !d;
    if (label.hidden) return;
    const role =
      d.id === selected
        ? ""
        : callers.has(d.id) && targets.has(d.id)
          ? "Caller and target · "
          : callers.has(d.id)
            ? "Caller · "
            : targets.has(d.id)
              ? "Target · "
              : "";
    if (label.textContent !== role + d.name || !labelWidth) {
      label.textContent = role + d.name;
      labelWidth = label.offsetWidth;
    }
    const x = width / 2 + (d.x - camera.x) * camera.z;
    const y = height / 2 + (d.y - camera.y) * camera.z;
    const r = 72 * camera.z + 6;
    const right = x + r + labelWidth < width;
    // On narrow layouts prefer the space above the actor over covering its callers.
    const above = !right && callers.size && y > r + 24;
    const left = right
      ? x + r
      : above
        ? Math.min(width - labelWidth - 4, x - labelWidth / 2)
        : x - r - labelWidth;
    const top = above ? y - r - 20 : y - 10;
    label.hidden = x < 0 || x > width || y < 0 || y > height;
    label.style.transform =
      "translate(" + Math.round(Math.max(4, left)) + "px," + Math.round(Math.max(4, top)) + "px)";
  }
  function paint() {
    const { x, y, z } = camera;
    const dx = width / 2 - x * z,
      dy = height / 2 - y * z;
    world.setAttribute("transform", `translate(${dx} ${dy}) scale(${z})`);
    find("#atlas-dots").setAttribute("patternTransform", `translate(${dx % 22} ${dy % 22})`);
    percentage.textContent = Math.round(z * 100) + "%";
    if (overview !== z < 0.53) {
      overview = z < 0.53;
      svg.classList.toggle("overview", overview);
      if (overview)
        svg.setAttribute(
          "aria-description",
          "Use the arrow keys to browse actors and Enter to focus. Zoom in to connect.",
        );
      else svg.removeAttribute("aria-description");
      // Traverse the overview with arrows. A single Tab leaves the map.
      const current = nodes.has(selected) ? selected : devices[0].id;
      for (const [id, el] of nodes) el.tabIndex = overview && id !== current ? -1 : 0;
    }
    orient();
    svg.classList.toggle("compact", z < 0.79);
  }
  function size(reset = false) {
    width = svg.clientWidth;
    const isolated = !!find(".map-demand");
    height = svg.clientHeight - (isolated ? 0 : 52);
    labelWidth = undefined;
    if (width <= 0 || height <= 0) return;
    const right = Math.max(...devices.map((d) => d.x));
    const bottom = Math.max(...devices.map((d) => d.y));
    fit = Math.max(0.01, Math.min(1.45, (width - 16) / (right + 88), (height - 24) / (bottom + 62)));
    if (reset || camera.fitted || !camera.z) {
      Object.assign(camera, { x: (104 + right) / 2, y: (80 + bottom) / 2, z: fit, fitted: true });
    }
    paint();
  }
  size(changed);
  camera.observer = new ResizeObserver(() => {
    if (container.isConnected) size();
    else camera.observer.disconnect();
  });
  camera.observer.observe(container);
  function zoom(value, dx = 0, dy = 0) {
    const z = Math.max(Math.min(fit, 0.25), Math.min(3, value));
    camera.x += dx * (1 / camera.z - 1 / z);
    camera.y += dy * (1 / camera.z - 1 / z);
    camera.z = z;
    camera.fitted = false;
    paint();
  }
  function point(event) {
    const rect = svg.getBoundingClientRect();
    return { x: event.clientX - rect.x - width / 2, y: event.clientY - rect.y - height / 2 };
  }
  svg.addEventListener(
    "wheel",
    (event) => {
      event.preventDefault();
      const p = point(event);
      const delta = event.deltaY * (event.deltaMode ? 16 : 1);
      zoom(camera.z * Math.exp(-delta * (event.ctrlKey ? 0.012 : 0.002)), p.x, p.y);
    },
    { passive: false },
  );
  find("[data-camera=focus]").disabled = !actors[selected];
  find(".atlas-tools").onclick = (event) => {
    const action = event.target.closest("button")?.dataset.camera;
    if (action === "in") zoom(camera.z * 1.3);
    if (action === "out") zoom(camera.z / 1.3);
    if (action === "reset") zoom(1);
    if (action === "fit" || action === "focus") {
      camera.local = action === "focus";
      camera.fitted = true;
      mountMap(container, actors, selected, render, pick, connect);
    }
  };

  const deviceAt = (el) => el?.closest("[data-node],[data-port]");
  const index = (el) => Number(el?.dataset.node ?? el?.dataset.port);
  let source, start, pinch;
  const pointers = new Map();
  function clearGesture() {
    pointers.clear();
    source = start = pinch = undefined;
    destination.hidden = true;
    drag.removeAttribute("d");
    find(".atlas-target")?.classList.remove("atlas-target");
    svg.classList.remove("connecting", "panning");
    status.textContent = message;
  }
  function begin(id) {
    source = id;
    svg.classList.add("connecting");
    status.textContent = "Choose a destination · Esc to cancel";
  }
  function choose(id) {
    clearGesture();
    begin(id);
    const taken = new Set(actors[id].connections?.map((link) => link.target));
    destination.replaceChildren(new Option("Connect " + serviceName(actors[id].name) + " to…", ""));
    actors.forEach((actor, i) => {
      if (actor.name && !taken.has(actor.name)) destination.add(new Option(serviceName(actor.name), String(i)));
    });
    destination.hidden = false;
    destination.focus({ preventScroll: true });
  }
  destination.onchange = () => {
    if (!destination.value) return clearGesture();
    const id = Number(destination.value),
      from = source;
    clearGesture();
    connect(from, id);
  };
  destination.onkeydown = (event) => {
    if (event.key === "Escape") {
      find(`[data-port="${source}"]`)?.focus({ preventScroll: true });
      clearGesture();
      event.stopPropagation();
    }
  };
  function activate(id) {
    const from = source;
    clearGesture();
    if (!byId.has(id)) return;
    if (from !== undefined) {
      if (actors[from].connections?.some((c) => c.target === actors[id].name)) {
        status.textContent = "Already connected";
        status.classList.add("duplicate");
      } else connect(from, id);
      return;
    }
    const focus = camera.z < 0.53 && !camera.local;
    if (focus) camera.local = true;
    pick(id);
    if (focus && container.contains(svg)) mountMap(container, actors, id, render, pick, connect);
  }
  svg.onmouseover = (event) => {
    if (source !== undefined) return;
    const id = index(deviceAt(event.target));
    for (const wire of svg.querySelectorAll(".wire"))
      wire.classList.toggle("hot", Number(wire.dataset.from) === id || Number(wire.dataset.to) === id);
    if (!status.classList.contains("duplicate"))
      status.textContent = overview ? message : (byId.get(id)?.name ?? message);
    preview = id;
    orient();
  };
  svg.onmouseleave = () => {
    status.classList.remove("duplicate");
    for (const wire of svg.querySelectorAll(".hot")) wire.classList.remove("hot");
    if (source === undefined) status.textContent = message;
    preview = undefined;
    orient();
  };
  svg.onpointerdown = (event) => {
    if (event.button !== 0) return;
    status.classList.remove("duplicate");
    const device = deviceAt(event.target);
    svg.setPointerCapture(event.pointerId);
    pointers.set(event.pointerId, point(event));
    if (pointers.size === 2) {
      const [a, b] = pointers.values();
      pinch = { distance: Math.hypot(a.x - b.x, a.y - b.y), z: camera.z };
      return;
    }
    start = { ...point(event), id: index(device), x0: camera.x, y0: camera.y, moved: false };
    if (device?.hasAttribute("data-port")) begin(start.id);
  };
  svg.onpointermove = (event) => {
    if (!pointers.has(event.pointerId)) return;
    const p = point(event);
    pointers.set(event.pointerId, p);
    if (pinch) {
      const [a, b] = pointers.values();
      const ratio = Math.hypot(a.x - b.x, a.y - b.y) / Math.max(1, pinch.distance);
      zoom(pinch.z * ratio, (a.x + b.x) / 2, (a.y + b.y) / 2);
      return;
    }
    const dx = p.x - start.x,
      dy = p.y - start.y;
    if (!start.moved && Math.hypot(dx, dy) < 4) return;
    start.moved = true;
    if (source !== undefined) {
      const origin = byId.get(source);
      drag.setAttribute(
        "d",
        curve(origin.x + port, origin.y, camera.x + p.x / camera.z, camera.y + p.y / camera.z),
      );
      find(".atlas-target")?.classList.remove("atlas-target");
      const target = deviceAt(document.elementFromPoint(event.clientX, event.clientY));
      find(`[data-node="${index(target)}"]`)?.classList.add("atlas-target");
    } else {
      svg.classList.add("panning");
      camera.fitted = false;
      camera.x = start.x0 - dx / camera.z;
      camera.y = start.y0 - dy / camera.z;
      paint();
    }
  };
  svg.onpointercancel = clearGesture;
  svg.onpointerup = (event) => {
    if (!pointers.has(event.pointerId)) return;
    if (pinch || (start.moved && source === undefined)) return clearGesture();
    if (source !== undefined && start.moved)
      return activate(index(deviceAt(document.elementFromPoint(event.clientX, event.clientY))));
    if (source !== undefined && source === start.id) return choose(source);
    activate(start.id);
  };
  svg.addEventListener("focusin", (event) => {
    const d = byId.get(index(deviceAt(event.target)));
    if (!d || (!overview && !event.target.matches(":focus-visible"))) return;
    preview = d.id;
    if (
      Math.abs(d.x - camera.x) * camera.z > width / 2 - 60 * camera.z ||
      Math.abs(d.y - camera.y) * camera.z > height / 2 - 65 * camera.z
    ) {
      Object.assign(camera, { x: d.x, y: d.y, fitted: false });
      paint();
    }
    if (source === undefined) status.textContent = overview ? message : d.name;
    orient();
  });
  svg.addEventListener("focusout", () => {
    preview = undefined;
    if (source === undefined) status.textContent = message;
    orient();
  });
  svg.onkeydown = (event) => {
    const device = deviceAt(event.target);
    if (event.key === "Escape") clearGesture();
    else if (event.key === "+" || event.key === "=") zoom(camera.z * 1.3);
    else if (event.key === "-") zoom(camera.z / 1.3);
    else if (overview && device && event.key.startsWith("Arrow")) {
      const next = nodes.get(adjacent(devices, index(device), event.key));
      device.tabIndex = -1;
      next.tabIndex = 0;
      next.focus({ preventScroll: true });
    } else if (device && ["Enter", " "].includes(event.key)) {
      if (device.hasAttribute("data-port")) choose(index(device));
      else activate(index(device));
    } else return;
    event.preventDefault();
    event.stopPropagation();
  };
  svg.onclick = (event) => {
    if (event.detail !== 0) return;
    const device = deviceAt(event.target);
    if (device?.hasAttribute("data-port")) choose(index(device));
    else activate(index(device));
  };
  if (saved.camera) find(`[data-camera="${saved.camera}"]`)?.focus({ preventScroll: true });
  else if (saved.node) find(`[data-node="${saved.node}"]`)?.focus({ preventScroll: true });
}
