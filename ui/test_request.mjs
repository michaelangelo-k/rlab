import assert from "node:assert/strict";
import test from "node:test";
import { requestTrace } from "./request.js";

const graph = {
  nodes: ["web", "worker", "store"].map((id) => ({ id, routes: [id + ".get"] })),
  edges: [
    { source: "web", target: "worker" },
    { source: "worker", target: "store" },
  ],
};

function event(operation, service, tick_ms, kind) {
  return { root: "1", operation, target: service + ".get", tick_ms, kind, count: 1 };
}

// Two parallel copies of the same call create identical service paths.
// Only the operation IDs distinguish which branch retries.
const events = [
  event(1, "web", 0, "start"),
  event(3, "worker", 0, "start"),
  event(4, "worker", 0, "start"),
  event(5, "store", 1, "start"),
  event(6, "store", 1, "start"),
  event(6, "store", 1, "pool_full"),
  event(8, "store", 2, "retry"),
  event(8, "store", 3, "timeout"),
  event(3, "worker", 3, "downstream"),
  event(5, "store", 3, "detached"),
  event(5, "store", 3, "cancelled"),
  event(4, "worker", 3, "cancelled"),
  event(1, "web", 3, "downstream"),
  event(5, "store", 9, "released"),
];

const requests = [
  { id: "6", parent: "3", attempt: 1 },
  { id: "8", parent: "3", attempt: 2 },
  { id: "1", parent: null, attempt: 1 },
  { id: "4", parent: "1", attempt: 1 },
  { id: "3", parent: "1", attempt: 1 },
  { id: "5", parent: "4", attempt: 1, replica: "store-2" },
];

test("parallel attempts retain their exact parent and terminal times, including same-tick failures", () => {
  const trace = requestTrace({ events, requests }, graph);
  assert.equal(trace.complete, true);
  assert.equal(trace.root, "1");
  assert.deepEqual([trace.start, trace.end], [0, 9]);
  assert.deepEqual(
    trace.hops.map((h) => [h.id, h.parent, h.depth, h.start, h.end, h.outcome]),
    [
      ["1", null, 0, 0, 3, "downstream"],
      ["3", "1", 1, 0, 3, "downstream"],
      ["4", "1", 1, 0, 3, "cancelled"],
      ["5", "4", 2, 1, 3, "cancelled"],
      ["6", "3", 2, 1, 1, "pool_full"],
      ["8", "3", 2, 2, 3, "timeout"],
    ],
  );
  assert.deepEqual(
    trace.edges.map((e) => [e.parent, e.operation, e.source, e.target]),
    [
      ["1", "3", "web", "worker"],
      ["1", "4", "web", "worker"],
      ["4", "5", "worker", "store"],
      ["3", "6", "worker", "store"],
      ["3", "8", "worker", "store"],
    ],
  );
  const detached = trace.hops[3];
  assert.deepEqual([detached.detached, detached.released, detached.replica], [3, 9, "store-2"]);
  assert.equal(trace.hops[5].retry, true);
  assert.equal(trace.hops[5].attempt, 2);
});

test("identical timings and configuration cannot substitute for parent evidence", () => {
  const missing = requestTrace({ events, requests: [] }, graph);
  assert.equal(missing.complete, false);
  assert.deepEqual(missing.edges, []);
  assert.equal(missing.hops[3].depth, null);
  assert.equal(missing.hops[5].attempt, null);
  const swapped = requests.map((r) =>
    r.parent === "3" || r.parent === "4" ? { ...r, parent: r.parent === "3" ? "4" : "3" } : r,
  );
  const trace = requestTrace({ events, requests: swapped }, graph);
  assert.deepEqual(
    trace.edges.slice(2).map((e) => e.parent),
    ["3", "4", "4"],
  );
});

test("a partial page exposes missing outcomes and preserves lossless operation IDs", () => {
  const id = "9007199254740993";
  const partial = requestTrace(
    {
      events: [event(1, "web", 8, "start"), event(id, "worker", 9, "start")],
      requests: [{ id, parent: 1, attempt: 1 }],
      next_offset: 2,
    },
    graph,
  );
  assert.equal(partial.complete, false);
  assert.equal(partial.edges[0].operation, id);
  assert.equal(partial.hops[1].outcome, null);
  assert.equal(partial.hops[1].end, null);
});

test("reject mixed requests, aggregate rows and conflicting identities", () => {
  for (const extra of [
    { ...events[0], root: "2" },
    { ...events[0], operation: Number.MAX_SAFE_INTEGER + 1 },
    { ...events[0], operation: 9, count: 2 },
    event(6, "web", 1, "ok"),
    event(6, "store", 1, "ok"),
  ]) {
    assert.throws(() => requestTrace({ events: [...events, extra], requests }, graph));
  }
  assert.throws(() => requestTrace({ events, requests: [...requests, { id: 8, parent: 4 }] }, graph));
});

test("fractional milliseconds preserve order and identity within a displayed interval", () => {
  const events = [event(1, "web", 1.01, "start"), event(1, "web", 1.11, "2xx")];
  const data = { events, requests: [{ id: "1", parent: null, attempt: 1 }] };
  const trace = requestTrace(data, graph);
  assert.deepEqual([trace.start, trace.end], [1.01, 1.11]);
  assert.throws(() =>
    requestTrace({ ...data, events: [events[0], { ...events[1], tick_ms: Infinity }] }, graph),
  );
});
