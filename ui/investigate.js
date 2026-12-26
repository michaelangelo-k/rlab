import { cityName, roleName, operationName, routeName } from "./display.js";
import { windowText } from "./playhead.js";
import { callTree } from "./request-map.js";
import { requestTrace } from "./request.js";

const item = (id, label, note = "", value = "", bad = false) => ({ id: String(id), label, note, value, bad });
const reason = (kind) =>
  ({
    downstream: "Downstream failure",
    acquire_timeout: "Acquire timeout",
    connection_limit: "Connection limit",
    pool_full: "Pool full",
    queue_full: "Queue full",
    ok: "OK",
  })[kind] ?? (kind ? kind[0].toUpperCase() + kind.slice(1) : "No outcome");
const fault = (kind) => kind && !["downstream", "ok", "2xx", "3xx", "cancelled"].includes(kind);
function reveal(element, padding = 0) {
  if (!element) return;
  const box = element.parentElement,
    parent = box.getBoundingClientRect(),
    rect = element.getBoundingClientRect();
  if (rect.top < parent.top + padding) box.scrollTop += rect.top - parent.top - padding;
  else if (rect.bottom > parent.bottom) box.scrollTop += rect.bottom - parent.bottom;
}

// The original map, inspector and simulation clock stay mounted. Only the
// request clock moves when stepping through operations across interval edges.
export function investigate({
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
  current,
  model,
  expand,
}) {
  const $ = (s) => page.querySelector(s),
    panel = $("#investigation"),
    bar = $("#request-bar"),
    treeBox = $("#request-tree");
  const waterfall = document.createElement("div");
  waterfall.id = "request-waterfall";
  $("#rack").append(waterfall);
  const routes = Object.keys(contents.report.routes)
    .filter((r) => contents.report.routes[r]?.failures)
    .sort();
  const ms = (t) => num(t) + " ms";
  let anchor,
    generation = 0,
    list,
    selected,
    trace,
    tree,
    tick,
    scroll,
    previous,
    expanded,
    origin;
  let pathModel, rows, buttons, index, cursors, timer, stateUpdate;
  const kinds = [
    "timeout",
    "acquire_timeout",
    "queue_full",
    "pool_full",
    "connection_limit",
    "unavailable",
    "4xx",
    "5xx",
    "downstream",
    "cancelled",
  ];
  function pauseRequest() {
    clearTimeout(timer);
    timer = null;
    const play = $("#play-request");
    if (play) play.setAttribute("aria-label", "Play request");
  }
  function toggleRequest() {
    if (timer != null) return pauseRequest();
    const { start, end } = trace;
    if (tick === end) seekRequest(start);
    $("#play-request").setAttribute("aria-label", "Pause request");
    // Match the request's virtual timeline. Individual spans are often
    // shorter than one display refresh, so stretch the complete interval.
    const msPerTick = Math.max(1, Math.min(600, 5400 / (end - start)));
    const from = tick,
      began = performance.now();
    function advance() {
      const t = Math.min(end, from + Math.floor((performance.now() - began) / msPerTick));
      if (t !== tick) seekRequest(t);
      if (t === end) pauseRequest();
      else timer = setTimeout(advance, Math.min(80, Math.max(30, msPerTick)));
    }
    advance();
  }
  function seekRequest(t) {
    let nearest;
    for (const h of trace.hops)
      if (h.start != null && h.start <= t && (!nearest || h.start >= nearest.start)) nearest = h;
    mark(nearest?.id ?? selected, t, true);
  }
  function clearRequest() {
    if (!trace) return;
    clearTimeout(stateUpdate);
    pauseRequest();
    tree?.stop();
    tree = null;
    treeBox.hidden = true;
    bar.hidden = true;
    bar.replaceChildren();
    waterfall.replaceChildren();
    page.classList.remove("tracing", "tree-mode");
    map.unfollow();
    trace = pathModel = rows = buttons = index = cursors = null;
  }
  function close(restore = true) {
    if (anchor == null) return;
    generation++;
    anchor = null;
    clearRequest();
    list = undefined;
    page.classList.remove("listing");
    panel.hidden = true;
    panel.replaceChildren();
    if (restore) {
      if (expanded) expand(true);
      origin?.focus({ preventScroll: true });
      if (scroll != null && innerWidth <= 900) window.scrollTo(0, scroll);
    }
  }
  function status(text) {
    const box = $("#loss-status");
    box.textContent = text;
    box.hidden = !text;
  }
  function present() {
    const { events = [], mode, from, to, offset, target, next_offset } = list;
    const grouped = mode === "replay";
    const choices = [item("", "All routes"), ...routes.map((r) => item(r, r))];
    if (target && !routes.includes(target)) choices.push(item(target, target));
    panel.innerHTML = render(32, {
      interval: to === from + 1 ? ms(from) : windowText(tracks, anchor),
      grouped,
      route: target,
      routes: choices,
      kind: list.kind || "",
      kinds: [item("", "All types"), ...kinds.map((k) => item(k, reason(k)))],
      rows: events.map((e, i) =>
        item(
          i,
          e.target,
          ms(e.tick_ms) + " · " + reason(e.kind),
          grouped && e.count > 1 ? "First of " + num(e.count) : "#" + e.root,
          !!fault(e.kind),
        ),
      ),
      result: events.length
        ? num(offset + 1) + "–" + num(offset + events.length) + " · " + (grouped ? "groups" : "operations")
        : "",
      prev: offset > 0,
      next: next_offset != null,
    });
    $("#loss-route").onchange = $("#loss-kind").onchange = () => load($("#loss-route").value);
    $("#loss-list").scrollTop = list.scroll || 0;
    if (list.pick != null) $("[data-loss='" + list.pick + "']")?.focus({ preventScroll: true });
  }
  async function load(target = "", offset = 0, match) {
    const ticket = ++generation;
    const from = match?.tick_ms ?? list?.from ?? anchor * tracks.width;
    const to = match ? from + 1 : (list?.to ?? Math.min(tracks.duration, from + tracks.width));
    const kind = $("#loss-kind")?.value || "";
    const root = match?.root ?? (offset > 0 ? list?.root : null);
    if (!list) {
      list = { from, to, target, offset };
      present();
    }
    status("Reading failures…");
    try {
      const data = await query("losses", {
        from,
        to,
        offset,
        target: target || null,
        kind: kind || null,
        root,
      });
      if (!valid() || ticket !== generation) return;
      list = { ...data, target, offset, kind, root };
      present();
      if (match) {
        const i = data.events.findIndex((e) =>
          match.root != null ? String(e.root) === String(match.root) : data.events.length === 1,
        );
        if (i >= 0 && data.events.length === 1) return follow(i);
        if (!data.events.length)
          status("No failure at this tick for that route. Choose another route or time.");
      }
    } catch (error) {
      if (valid() && ticket === generation) status(error.message);
    }
  }
  function open(source, match) {
    if (!$("#sim-trace")) return;
    dock.pause();
    dismiss();
    if (anchor != null) close(false);
    anchor = current().bin;
    previous = undefined;
    scroll = window.scrollY;
    origin = source;
    expanded = page.classList.contains("expanded");
    expand(false);
    page.classList.add("listing");
    panel.hidden = false;
    const service = current().service;
    const candidates = tracks.services.get(service)?.failed[anchor]
      ? contents.graph.nodes.find((n) => n.id === service)?.routes.filter((r) => routes.includes(r))
      : [];
    load(match?.target ?? (candidates?.length === 1 ? candidates[0] : ""), 0, match);
    if (innerWidth <= 900) panel.scrollIntoView({ block: "start" });
  }
  async function follow(i) {
    const event = list.events[i],
      ticket = ++generation;
    list.pick = i;
    list.scroll = $("#loss-list").scrollTop;
    status("Replaying request #" + event.root + "…");
    try {
      const data = await query("follow", event);
      if (!valid() || ticket !== generation) return;
      const path = requestTrace(data, contents.graph);
      if (path.root !== String(event.root) || !path.hops.some((h) => h.id === String(event.operation)))
        throw Error("The returned request does not contain this operation.");
      show(data, path, event);
    } catch (error) {
      if (valid() && ticket === generation) {
        clearRequest();
        present();
        status(error.message);
      }
    }
  }
  function show(data, path, event) {
    const { root, start, end, hops } = path;
    const group = data.group_count > 1 ? "First of " + num(data.group_count) + " · " : "";
    const first = hops.find((h) => h.id === root);
    const city = first && cityName(first.service);
    const local = city && hops.every((h) => cityName(h.service) === city);
    const info = render(33, {
      root,
      journey: city ? city + " · " + operationName(first.route) : "",
      scope:
        group +
        reason(event.kind) +
        " at " +
        ms(event.tick_ms) +
        ($("#timing-trial") ? " · " + $("#timing-trial").textContent : ""),
      time: ms(start) + " – " + ms(end) + " · " + ms(end - start),
      warning: path.complete ? "" : data.warning || "Partial trace. Only verified calls are linked.",
      hops: hops.map((h) =>
        item(
          h.id,
          local ? roleName(h.service) : h.route,
          (h.retry ? "Retry " + (h.attempt ?? "") + " · " : "") +
            (local ? operationName(h.route) : reason(h.outcome)),
          h.start == null || h.end == null ? "—" : ms(h.end - h.start),
          !!fault(h.outcome),
        ),
      ),
    });
    const controls = render(34, { position: "", start: ms(start), end: ms(end) });
    const chart = render(17, { events: data.events, tick: event.tick_ms, more: false });
    trace = path;
    pathModel = model();
    index = new Map(hops.map((h, i) => [h.id, i]));
    panel.innerHTML = info;
    bar.innerHTML = controls;
    bar.hidden = false;
    page.classList.add("tracing");
    waterfall.style.setProperty("--ops", Math.min(20, hops.length));
    waterfall.innerHTML = chart;
    for (const b of waterfall.querySelectorAll("[data-do]")) b.removeAttribute("data-do");
    rows = new Map(
      [...waterfall.querySelectorAll("button[data-operation]")].map((b) => [b.dataset.operation, b]),
    );
    buttons = new Map([...panel.querySelectorAll("[data-hop]")].map((b) => [b.dataset.hop, b]));
    if (local) {
      for (const h of hops) {
        const label = rows.get(h.id)?.querySelector(".wf-name");
        if (label) label.textContent = roleName(h.service) + " · " + operationName(h.route);
        buttons.get(h.id).title = routeName(h.route) + " · " + reason(h.outcome) + " · #" + h.id;
      }
    }
    cursors = waterfall.querySelectorAll(".wf-cursor");
    const slider = $("#trace-clock");
    slider.max = end - start;
    slider.disabled = start === end;
    slider.oninput = () => {
      pauseRequest();
      seekRequest(start + Number(slider.value));
    };
    $("#play-request").disabled = start === end;
    $("#play-request").onclick = toggleRequest;
    mark(String(event.operation), event.tick_ms);
    if (local && path.complete) layout(true);
    buttons.get(selected)?.focus({ preventScroll: true });
    if (innerWidth <= 900) bar.scrollIntoView({ block: "start" });
  }
  function mark(id, at, advancing = false) {
    if (!trace || !index.has(id)) return;
    const { hops, start, end } = trace,
      pos = index.get(id),
      h = hops[pos];
    if (!advancing) pauseRequest();
    selected = id;
    tick = at ?? h.end ?? h.start ?? start;
    $("#hop-index").textContent = num(pos + 1) + " / " + num(hops.length);
    $("#earlier-hop").disabled = pos === 0;
    $("#later-hop").disabled = pos === hops.length - 1;
    const clock = $("#trace-clock");
    clock.value = tick - start;
    clock.setAttribute("aria-valuetext", ms(tick));
    clock.title = ms(tick);
    const readout = $("#operation-readout");
    const title = document.createElement("b"),
      note = document.createElement("span");
    title.textContent =
      "#" + id + (h.parent ? " ← #" + h.parent : h.id === trace.root ? " · Ingress" : " · Caller unknown");
    const state =
      h.start != null && tick < h.start
        ? "Pending"
        : h.end == null || tick < h.end
          ? h.outcome === "acquire_timeout"
            ? "Waiting for a connection"
            : "In progress"
          : reason(h.outcome);
    note.textContent = ms(tick) + " · " + state + (h.attempt != null ? " · Attempt " + h.attempt : "");
    if (cityName(h.service)) {
      readout.title = title.textContent;
      title.textContent = roleName(h.service) + " · " + operationName(h.route);
      const caller = hops[index.get(h.parent)];
      if (h.outcome === "acquire_timeout" && h.end != null && tick >= h.end && h.start != null) {
        const subject = caller?.service ? roleName(caller.service) : "The caller";
        note.textContent =
          subject + " waited " + ms(h.end - h.start) + " for a connection. The query never started.";
      } else if (h.outcome === "downstream" && h.end != null && tick >= h.end) {
        note.textContent = "A dependency failed at " + ms(h.end) + ".";
      }
    }
    readout.replaceChildren(title, note);
    $("#current-hop").textContent = routeName(h.route) + " · " + ms(tick) + " · " + state;
    clearTimeout(stateUpdate);
    if (page.closest(".inspecting"))
      stateUpdate = setTimeout(() => {
        if (valid() && page.closest(".inspecting")) replay(h.service, tick, h.route, Number(trace.root));
      }, 160);
    if (id !== previous) {
      for (const [items, padding] of [
        [buttons, 0],
        [rows, 29],
      ]) {
        items.get(previous)?.removeAttribute("aria-current");
        items.get(id)?.setAttribute("aria-current", "true");
        reveal(items.get(id), padding);
      }
      previous = id;
    }
    if (end > start) {
      const x = (100 * (tick - start)) / (end - start) + "%";
      for (const cursor of cursors) {
        cursor.setAttribute("x1", x);
        cursor.setAttribute("x2", x);
      }
    }
    if (tree) tree.mark(id, tick);
    else map.follow(trace, id, tick, pathModel);
  }
  function layout(asTree) {
    page.classList.toggle("tree-mode", asTree);
    $("#in-system").setAttribute("aria-pressed", !asTree);
    $("#as-tree").setAttribute("aria-pressed", asTree);
    treeBox.hidden = !asTree;
    if (asTree) tree ??= callTree(treeBox, trace, (id) => mark(id));
    else {
      tree?.stop();
      tree = null;
    }
    mark(selected, tick);
  }
  function move(delta) {
    const next = trace.hops[index.get(selected) + delta];
    if (next) mark(next.id);
  }
  function click(e) {
    const b = e.target.closest("button");
    if (!b) return false;
    const d = b.dataset;
    if (d.loss != null) {
      follow(+d.loss);
      return true;
    }
    if (d.hop != null && panel.contains(b)) {
      mark(d.hop);
      return true;
    }
    if (waterfall.contains(b)) {
      if (d.operation) mark(d.operation);
      else if (b.classList.contains("wf-finding")) {
        const h = trace.hops.find((h) => h.end + ":" + h.route === d.value && fault(h.outcome));
        if (h) mark(h.id);
      }
      return true;
    }
    switch (b.id) {
      case "sim-trace":
      case "now-failed":
        open(b);
        break;
      case "inspect-state":
        inspect();
        break;
      case "loss-close":
      case "request-return":
      case "request-close":
        close();
        break;
      case "loss-back":
        load(list.target, Math.max(0, list.offset - 50));
        break;
      case "loss-more":
        load(list.target, list.next_offset);
        break;
      case "back-loss":
        clearRequest();
        previous = undefined;
        present();
        break;
      case "earlier-hop":
        move(-1);
        break;
      case "later-hop":
        move(1);
        break;
      case "as-tree":
        layout(true);
        break;
      case "in-system":
        layout(false);
        break;
      case "mobile-state":
      case "hop-state": {
        pauseRequest();
        const h = trace.hops[index.get(selected)];
        replay(h.service, tick, h.route, Number(trace.root));
        break;
      }
      default:
        if (anchor != null && b.closest(".net-tools,#activity")) close(false);
        return false;
    }
    return true;
  }
  // A click in the red lane opens that bucket. A drag remains a seek.
  const range = $("#sim-time");
  let down;
  range.addEventListener("pointerdown", (e) => {
    down = e.clientX;
  });
  range.addEventListener("pointerup", (e) => {
    const rect = range.getBoundingClientRect();
    if (
      Math.abs(e.clientX - down) < 4 &&
      e.clientY >= rect.top + rect.height * 0.75 &&
      !$("#sim-trace")?.disabled
    )
      open(range);
  });
  return {
    click,
    fromState(event) {
      open($("#sim-time"), event);
    },
    pinned: () => !!trace,
    selectMap(hit, operationId) {
      if (!trace) {
        if (anchor != null) close(false);
        return false;
      }
      const ids =
        typeof hit === "string"
          ? trace.hops.filter((h) => h.service === hit).map((h) => h.id)
          : trace.edges
              .filter((e) => e.source === hit.source && e.target === hit.target)
              .map((e) => e.operation);
      if (operationId && !ids.includes(selected)) mark(operationId);
      else if (ids.length) mark(ids[(ids.indexOf(selected) + 1) % ids.length]);
      return true;
    },
    change(i, running) {
      if (anchor != null && (i !== anchor || running)) close(false);
    },
    key(e) {
      if (anchor == null) return false;
      if (e.key === "Escape") {
        e.preventDefault();
        close();
        return true;
      }
      if (!trace || e.target.matches("input,select,textarea")) return e.key === "/";
      if (e.key === " " && !e.target.matches("button") && trace.start !== trace.end) {
        e.preventDefault();
        toggleRequest();
      }
      if (["ArrowLeft", "ArrowRight"].includes(e.key)) {
        e.preventDefault();
        move(e.key === "ArrowLeft" ? -1 : 1);
        if (panel.contains(e.target)) buttons.get(selected)?.focus({ preventScroll: true });
      }
      return true;
    },
    stop() {
      generation++;
      clearTimeout(stateUpdate);
      pauseRequest();
      tree?.stop();
    },
  };
}
