// Operation IDs are monotonically allocated per attempt, even for retries
// and sibling calls launched on the same tick. Keep decimal IDs intact.
function serial(value) {
  if (
    (typeof value === "number" && Number.isSafeInteger(value) && value > 0) ||
    (typeof value === "string" && /^[1-9][0-9]*$/.test(value))
  )
    return String(value);
  throw Error("Missing or imprecise operation ID.");
}

const outcomes = new Set([
  "ok",
  "2xx",
  "3xx",
  "4xx",
  "5xx",
  "downstream",
  "cancelled",
  "timeout",
  "unavailable",
  "queue_full",
  "pool_full",
  "acquire_timeout",
  "connection_limit",
]);

function record(hop, event) {
  const { kind, tick_ms: tick } = event;
  if (!Number.isSafeInteger(tick) || tick < 0 || hop.route !== event.target)
    throw Error("Inconsistent operation evidence.");
  if (kind === "start" || kind === "retry") {
    if (hop.start !== null) throw Error("Duplicate operation start.");
    hop.start = tick;
    hop.retry = kind === "retry";
    if (!hop.retry) hop.attempt = 1;
  } else if (kind === "detached" || kind === "released") {
    if (hop[kind] !== null) throw Error("Duplicate receiver event.");
    hop[kind] = tick;
  } else {
    if (!outcomes.has(kind) || hop.outcome !== null) throw Error("Unexpected operation outcome.");
    hop.end = tick;
    hop.outcome = kind;
  }
}

export function requestTrace(data, graph) {
  if (!data.events?.length) throw Error("No request events available.");
  const root = serial(data.events[0].root);
  const owners = new Map();
  for (const n of graph.nodes) for (const route of n.routes) owners.set(route, n.id);
  const byId = new Map();
  let start = Infinity,
    end = 0;
  for (const e of data.events) {
    if (serial(e.root) !== root || e.count !== 1) throw Error("Expected events for one request.");
    const id = serial(e.operation);
    if (!byId.has(id))
      byId.set(id, {
        id,
        route: e.target,
        service: owners.get(e.target) ?? null,
        parent: null,
        depth: id === root ? 0 : null,
        attempt: null,
        replica: null,
        start: null,
        end: null,
        outcome: null,
        retry: false,
        detached: null,
        released: null,
      });
    record(byId.get(id), e);
    start = Math.min(start, e.tick_ms);
    end = Math.max(end, e.tick_ms);
  }
  // An event identifies its request, but only replay evidence records its
  // caller. A configured route, an earlier start or a shared tick cannot
  // distinguish concurrent copies of a call.
  let complete = !data.incomplete && data.next_offset == null && byId.has(root);
  const linked = new Set();
  for (const request of data.requests ?? []) {
    const id = serial(request.id);
    if (linked.has(id)) throw Error("Duplicate operation metadata.");
    linked.add(id);
    const hop = byId.get(id);
    if (!hop) {
      complete = false;
      continue;
    }
    if (
      (request.route != null && request.route !== hop.route) ||
      (request.root != null && serial(request.root) !== root)
    )
      throw Error("Operation metadata belongs to another request or route.");
    if (request.parent != null) hop.parent = serial(request.parent);
    if (request.attempt != null) {
      const n = request.attempt;
      const retry = n > 1;
      if (!Number.isSafeInteger(n) || n < 1 || (hop.start !== null && retry !== hop.retry))
        throw Error("Operation attempt disagrees with recorded start.");
      hop.attempt = n;
      hop.retry = retry;
    }
    hop.replica = request.replica ?? null;
  }
  const hops = [...byId.values()].sort(
    (a, b) => a.id.length - b.id.length || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
  );
  const edges = [];
  const seen = new Set();
  for (const hop of hops) {
    if (
      hop.start == null ||
      hop.end == null ||
      hop.service == null ||
      (hop.detached == null) !== (hop.released == null)
    )
      complete = false;
    if (hop.start != null && hop.end != null && hop.end < hop.start)
      throw Error("Operation outcome precedes its start.");
    const caller = byId.get(hop.parent);
    if ((hop.id === root && hop.parent != null) || (caller && !seen.has(caller.id)))
      throw Error("Invalid caller in request evidence.");
    seen.add(hop.id);
    if (hop.id === root) continue;
    if (!caller || !caller.service || !hop.service) {
      complete = false;
      continue;
    }
    if (caller.depth != null) hop.depth = caller.depth + 1;
    edges.push({ source: caller.service, target: hop.service, parent: caller.id, operation: hop.id });
  }
  return { root, start, end, hops, edges, complete };
}
