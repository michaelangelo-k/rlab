import assert from "node:assert/strict";
import test from "node:test";
import { connections, indexLinks, scopeLinks, layered } from "./connections.js";

const links = [
  { source: "a", target: "b", calls: 3, p99: 100, slow: 1 },
  { source: "b", target: "a", calls: 1, p99: 12, slow: 0 },
  { source: "b", target: "c", calls: 9, p99: 4, slow: 0 },
  { source: "c", target: "c", calls: 1, p99: 102, slow: 1 },
];
const nodes = ["a", "b", "c", "d"].map((id) => ({ id }));

test("keep direction, count each self-call once and retain isolated nodes", () => {
  const data = indexLinks(nodes, links);
  assert.equal(data.get("c").calls, 10);
  assert.equal(data.get("a").out[0], links[0]);
  assert.equal(data.get("a").in[0], links[1]);
  assert.equal(data.get("d").calls, 0);
  assert.deepEqual(scopeLinks(links, 2, true), [links[0]]);
});
test("configured links group operations by ordered endpoints without inventing calls", () => {
  const edge = { source: "a", target: "b", calls: [{ source_route: "a.x" }] };
  const pairs = connections([edge, edge, { ...edge, source: "c", calls: [] }]);
  assert.equal(pairs.length, 2);
  assert.equal(pairs[0].config.length, 2);
  assert.equal(pairs[0].calls, undefined);
  assert.equal(pairs[1].config[0].calls.length, 0);
});
test("a corridor has readable layers with the source on the left", () => {
  const result = layered("a", [links[0], links[2]]);
  const xs = result.map((n) => n.x);
  assert.ok(xs[0] < xs[1] && xs[1] < xs[2]);
  assert.deepEqual(
    result.map((n) => n.id),
    ["a", "b", "c"],
  );
});
