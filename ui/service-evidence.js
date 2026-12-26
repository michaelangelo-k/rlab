import { remember, showList } from "./system.js";
import { operationName, routeName } from "./display.js";

const words = (value) => value.replaceAll("_", " ");
const selectedRoute = new WeakMap();

export function operationNote(entry, num) {
  if (!entry?.failures) return "";
  const rate = (100 * entry.failures) / entry.completed;
  const percent = rate < 0.001 ? "<0.001" : rate > 99.999 && rate < 100 ? ">99.999" : num(rate);
  const reasons = Object.entries(entry.reasons)
    .sort((a, b) => b[1] - a[1])
    .map(([kind, n]) => num(n) + " " + words(kind));
  return [percent + "% failed", ...reasons].join(" · ");
}

function add(parent, tag, text, cls = "") {
  const el = document.createElement(tag);
  el.className = cls;
  el.textContent = text;
  parent.append(el);
  return el;
}

export async function serviceEvidence({
  id,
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
  range,
  valid,
}) {
  const box = document.createElement("div");
  box.className = "service-evidence";
  const count = (n, what) => num(n) + " " + what + (n === 1 ? "" : "s");
  const summary = panel.querySelector(".net-summary");
  if (observed) {
    // The sample covers both directions, including calls hidden by link filters.
    const data = await remember(JSON.stringify(["detail", id, range.from, range.to]), () =>
      query("detail", { actor: id, ...range }),
    ).catch(() => null);
    if (!valid()) return;
    summary.after(box);
    if (!data?.counts) {
      box.textContent = data ? "No calls in this interval." : "Call details unavailable.";
      return;
    }
    const line = add(box, "div", "");
    add(line, "span", "All " + count(data.counts, "call") + " · both ways");
    const open = add(line, "button", count(data.traces.length, "trace") + " ↗", "service-traces");
    open.onclick = () =>
      showList(
        dialog,
        "Traces · " + id,
        data.traces.map((t) =>
          row(
            t.id,
            t.id,
            count(t.calls, "call") + " · " + num(t.linked) + " linked",
            num(t.duration) + " ms",
          ),
        ),
        trace,
      );
    const rtt = add(box, "div", "");
    add(rtt, "span", "RTT");
    for (const [label, i] of [
      ["p50", 0],
      ["p99", 2],
      ["Max", 3],
    ]) {
      const metric = add(rtt, "span", label + " ");
      add(metric, "b", num(data.times[i]) + " ms");
    }
    add(box, "span", data.modes.map(([k, v]) => k.toUpperCase() + " " + num(v)).join(" · "));
    return;
  }

  // Failure events belong to an operation over the whole recording, independent of the playhead.
  const report = contents.report.routes;
  const routes = contents.graph.nodes.find((n) => n.id === id).routes;
  const losses = (route) => run.meta.mode !== "metrics" && report[route]?.failures;
  const mapped = (route) => study && route !== id + ".receive";
  const choices = routes
    .filter((r) => losses(r) || mapped(r))
    .sort((a, b) => (report[b]?.failures || 0) - (report[a]?.failures || 0));
  if (!choices.length) return;
  summary.after(box);
  if (
    study &&
    routes.every((r) => r.startsWith(id + ".mc_from_")) &&
    !contents.graph.edges.some((e) => e.target === id || e.source === id)
  )
    add(box, "span", "Direct cache demand · no caller pool");
  const initial = choices.includes(selectedRoute.get(panel)) ? selectedRoute.get(panel) : choices[0];
  const head = add(box, "div", "");
  add(head, "span", "Full run");
  if (choices.length === 1) add(head, "b", operationName(choices[0]));
  else {
    const choose = add(head, "select", "");
    choose.setAttribute("aria-label", "Evidence for operation");
    for (const route of choices) choose.add(new Option(operationName(route), route));
    choose.value = initial;
    choose.onchange = () => {
      selectedRoute.set(panel, choose.value);
      load(choose.value);
    };
  }
  const links = add(box, "div", "");
  let version = 0;
  async function load(route) {
    const selected = ++version;
    links.replaceChildren();
    const [eventResult, originResult] = await Promise.allSettled([
      losses(route) && remember("event/" + run.id + "/" + route, () => query("events", { target: route })),
      mapped(route) && remember("origin/" + route, () => query("origin", { entry: route })),
    ]);
    if (!valid() || selected !== version) return;
    const event = eventResult.value?.events?.[0];
    const source = originResult.value;
    if (event) {
      const loss = add(
        links,
        "button",
        "First " + words(event.kind) + " · " + num(event.tick_ms) + " ms ↗",
        "first-loss",
      );
      loss.title = routeName(route) + " · full run";
      loss.onclick = () => replay(id, event.tick_ms, route, event.root);
    }
    if (source) {
      const link = add(
        links,
        "button",
        "Source · " + count(source.count, "observed call") + " ↗",
        "origin-link",
      );
      const path = source.caller + " → " + source.target;
      link.title = path + " · " + source.interface;
      link.onclick = () =>
        showList(
          dialog,
          source.mode.toUpperCase() + " · " + source.interface,
          source.calls.map((c) => row(c.id, c.id, path, num(c.count) + " in trace")),
          trace,
        );
    }
    if (losses(route) && !event) add(links, "span", "First failure unavailable.");
    if (originResult.status === "rejected") add(links, "span", "Source calls unavailable.");
    if (!links.childElementCount) {
      if (choices.length === 1) box.hidden = true;
      else links.textContent = "No matching source calls.";
    }
  }
  await load(initial);
}
