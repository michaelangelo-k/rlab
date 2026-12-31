import { alignTrees } from "./territory.js";
import test from "node:test";
import assert from "node:assert/strict";
import { intervalAt, episodes, indexMotion, totalsAt, pressure, recent } from "./playhead.js";

test("scrub aligns disjoint half-open buckets and includes the drain", () => {
  assert.deepEqual(
    [0, 49, 50, 100, 101, 301].map((t) => intervalAt(t, 50, 101)),
    [0, 0, 1, 2, 2, 2],
  );
  assert.deepEqual(episodes([0, 1, 2, 0, 0, 3, 1]), [1, 5]);
});
test("pool priming, short grants and simultaneous service pressure are separate observations", () => {
  const data = {
    width: 10,
    duration: 20,
    requests: [17, 0],
    failedRequests: [0, 1],
    rows: [
      { name: "edge", calls: [10, 7], failed: [0, 1], queue: [3, 2], workerFull: [1, 0] },
      { name: "db", calls: [9, 7], failed: [0, 1], queue: [5, 0], workerFull: [0, 0] },
    ],
    edges: [
      {
        source: "edge",
        target: "db",
        grants: [16, 0],
        busy: [0, 5],
        limit: 5,
        waiting: [0, 1],
        full: [0, 4],
        touch: [5, 0],
      },
    ],
  };
  const index = indexMotion(data);
  assert.deepEqual(totalsAt(index, 0), {
    requests: 17,
    failed: 0,
    queue: 5,
    full: 0,
    grants: 16,
    waiting: 0,
  });
  assert.deepEqual(totalsAt(index, 1), { requests: 0, failed: 1, queue: 2, full: 1, grants: 0, waiting: 1 });
  assert.equal(index.services.get("db").calls[1], 7);
});
test("separate intervals keep clear windows and reveal the next pressure onset", () => {
  const items = pressure({
    rows: [{ name: "db", queue: [0, 1, 1, 0, 2], workerFull: [0, 0, 2, 0, 1], failed: [0, 0, 2, 0, 0] }],
    edges: [{ source: "issuer", target: "db", waiting: [0, 0, 0, 0, 0], full: [0, 1, 0, 0, 0] }],
  });
  assert.equal(items.length, 2);
  assert.deepEqual(items[0].starts, [1, 4]);
  assert.deepEqual(recent(items[0], 0), { label: "Later", at: 1, active: false });
  assert.deepEqual(recent(items[0], 2), { label: "2 failed", at: 1, active: true });
  assert.deepEqual(recent(items[0], 3), { label: "Clear", at: 4, active: false });
  assert.deepEqual(recent(items[1], 1), { label: "Full", at: 1, active: true });
});
test("compare isolated parallel call trees only when structure actually matches", () => {
  const nodes = [],
    links = [];
  for (let i = 0; i < 4; i++) {
    for (const id of ["root", "a", "b", "a0", "a1", "b0", "b1"]) nodes.push({ id: i + id, group: i });
    for (const parent of ["a", "b"]) {
      links.push({ source: i + parent, target: i + "root" });
      for (let j = 0; j < 2; j++) links.push({ source: i + parent + j, target: i + parent });
    }
  }
  assert.equal(alignTrees(nodes, links), true);
  assert.ok(nodes[0].x > nodes[1].x && nodes[1].x > nodes[3].x);
  assert.equal(nodes[0].y, nodes[7].y);
  assert.equal(alignTrees(nodes, links.slice(1)), false);
  assert.equal(alignTrees(nodes, [...links, { source: "0a", target: "1b" }]), false);
});

test("pool readings keep each protocol's grants and limit as the map combines traffic", () => {
  const edges = ["http1", "postgres_simple"].map((protocol, i) => ({
    source: "api",
    target: "mix",
    protocol,
    limit: 5 + i,
    grants: [10],
    busy: [2],
    waiting: [0],
    full: [0],
    touch: [0],
  }));
  const motion = indexMotion({ edges, rows: [] });
  assert.equal([...motion.links.values()][0].grants[0], 20);
  assert.deepEqual(
    [...motion.pools.values()].map((p) => [p.grants[0], p.busy[0], p.limit]),
    [
      [10, 2, 5],
      [10, 2, 6],
    ],
  );
});
