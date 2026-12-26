import assert from "node:assert/strict";
import test from "node:test";
import { corridors, neighborhood } from "./paths.js";

const link = (source, target) => Object.freeze({ source, target });

function checkSelection(result, nodes, edges) {
  assert.deepEqual(result.nodes, new Set(nodes));
  assert.equal(result.edges.size, edges.length);
  for (const edge of edges) assert.ok(result.edges.has(edge), "expected original link object");
}

test("all shortest routes survive a split, a merge and a second split", () => {
  const links = [
    link("a", "b"), link("a", "c"), link("b", "d"), link("c", "d"),
    link("d", "e"), link("d", "f"), link("e", "g"), link("f", "g"),
  ];
  const network = [...links, link("a", "dead"), link("b", "c"), link("d", "a"), link("g", "g")];
  for (const edges of [network, network.toReversed()]) {
    const result = corridors(edges, "a", "g");
    assert.equal(result.hops, 4);
    assert.equal(result.count, 4);
    checkSelection(result, ["a", "b", "c", "d", "e", "f", "g"], links);
  }
});

test("a direct call wins over an indirect route, and direction matters", () => {
  const direct = link("a", "c");
  const network = [link("a", "b"), link("b", "c"), direct];
  const result = corridors(network, "a", "c");
  assert.equal(result.hops, 1);
  assert.equal(result.count, 1);
  checkSelection(result, ["a", "c"], [direct]);
  assert.deepEqual(corridors(network, "c", "a"), {
    hops: null, count: 0, nodes: new Set(), edges: new Set(),
  });
  assert.deepEqual(corridors([], "a", "a"), {
    hops: 0, count: 1, nodes: new Set(["a"]), edges: new Set(),
  });
});

test("two-hop exploration follows callers and dependencies without switching direction", () => {
  const incoming = [link("b", "c"), link("a", "b")];
  const outgoing = [link("c", "d"), link("d", "e")];
  const edges = [...incoming, ...outgoing, link("b", "sibling"), link("peer", "d"),
    link("e", "third"), link("earlier", "a")];
  checkSelection(neighborhood(edges, "c", 1, "both"), ["b", "c", "d"], [incoming[0], outgoing[0]]);
  checkSelection(neighborhood(edges, "c", 2, "in"), ["a", "b", "c"], incoming);
  checkSelection(neighborhood(edges, "c", 2, "out"), ["c", "d", "e"], outgoing);
  checkSelection(neighborhood(edges, "c", 2, "both"), ["a", "b", "c", "d", "e"], [...incoming, ...outgoing]);
  checkSelection(neighborhood(edges, "isolated", 2, "both"), ["isolated"], []);
});

test("reciprocal calls remain separately selectable in either direction", () => {
  const forward = link("x", "y"), reverse = link("y", "x");
  const edges = [forward, reverse];
  checkSelection(neighborhood(edges, "x", 1, "in"), ["x", "y"], [reverse]);
  checkSelection(neighborhood(edges, "x", 1, "out"), ["x", "y"], [forward]);
  checkSelection(neighborhood(edges, "x", 2, "both"), ["x", "y"], edges);
  assert.throws(() => neighborhood(edges, "x", 3, "in"), RangeError);
  assert.throws(() => neighborhood(edges, "x", 2, "sideways"), RangeError);
});
