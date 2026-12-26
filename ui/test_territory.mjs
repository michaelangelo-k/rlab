import assert from "node:assert/strict";
import test from "node:test";
import { territory } from "./territory.js";

const ids = (...items) => items.map((id) => ({ id }));
const edge = (source, target, calls = 1) => ({ source, target, calls });

function assertReadable(nodes) {
  let min = Infinity;
  for (const [i, n] of nodes.entries()) {
    assert.ok(n.x >= 40 && n.x <= 1160 && n.y >= 40 && n.y <= 680);
    for (let j = 0; j < i; j++) min = Math.min(min, (n.x - nodes[j].x) ** 2 + (n.y - nodes[j].y) ** 2);
  }
  assert.ok(min >= 8 ** 2, "closest pair: " + Math.sqrt(min));
}

test("observed links can be reciprocal, with unconnected services still present", () => {
  const actors = ids("a", "b", "c", "extra");
  const links = [edge("a", "b"), edge("b", "a", 220), edge("b", "c"), edge("c", "c")];
  const layout = territory(actors, links);
  assert.deepEqual(layout.nodes.map((n) => n.id).sort(), ["a", "b", "c", "extra"]);
  assert.deepEqual(layout, territory([...actors].reverse(), [...links].reverse()));
  const connected = layout.nodes.filter((n) => n.id !== "extra");
  assert.equal(new Set(connected.map((n) => n.group)).size, 1);
  assert.notEqual(connected[0].group, layout.nodes.find((n) => n.id === "extra").group);
  assert.deepEqual(territory([], []), { nodes: [], groups: [] });
});

test("separates two busy neighborhoods sharing a single weak dependency", () => {
  const actors = ids("a", "b", "c", "d", "e", "f");
  const links = [
    edge("a", "b", 30),
    edge("a", "c", 100),
    edge("b", "c", 40),
    edge("d", "e", 40),
    edge("e", "f", 80),
    edge("d", "f", 60),
    edge("a", "f"),
  ];
  const { groups, nodes } = territory(actors, links);
  assert.equal(groups.length, 2);
  assert.deepEqual(
    groups
      .map((g) =>
        nodes
          .filter((n) => n.group === g.id)
          .map((n) => n.id)
          .sort(),
      )
      .sort(),
    [
      ["a", "b", "c"],
      ["d", "e", "f"],
    ],
  );
  for (const g of groups) {
    assert.equal(g.count, 3);
    const center = nodes.find((n) => n.id === g.lead);
    assert.equal(center.group, g.id);
    for (const n of nodes) {
      const d = Math.hypot(n.x - g.x, n.y - g.y);
      assert.equal(d < 200, n.group === g.id);
    }
  }
});

test("keeps a large fleet inside the overview without overlapping service centers", () => {
  const actors = Array.from({ length: 782 }, (_, i) => ({ id: "svc" + i }));
  const links = actors.slice(1).map(({ id }, i) => edge(actors[Math.floor(i / 30) * 30].id, id));
  const { nodes, groups } = territory(actors, links);
  assert.equal(new Set(nodes.map((n) => n.id)).size, 782);
  assert.equal(
    groups.reduce((sum, g) => sum + g.count, 0),
    782,
  );
  assertReadable(nodes);
});

test("every spoke of a single hub shares its neighborhood", () => {
  const actors = ids("gateway", ...Array.from({ length: 50 }, (_, i) => "spoke" + i));
  const links = actors.slice(1).map(({ id }) => edge("gateway", id));
  const { groups } = territory(actors, links);
  assert.equal(groups.length, 1);
  assert.equal(groups[0].lead, "gateway");
  assert.equal(groups[0].count, actors.length);
});

test("a long chain retains readable contiguous neighborhoods", () => {
  const actors = Array.from({ length: 1200 }, (_, i) => ({ id: i + "t" }));
  const links = actors.slice(1).map(({ id }, i) => edge(actors[i].id, id));
  const { nodes, groups } = territory(actors, links);
  assert.ok(groups.length > 1);
  for (const group of groups) {
    const members = nodes.filter((n) => n.group === group.id);
    const indices = members.map((n) => parseInt(n.id, 10));
    assert.equal(Math.max(...indices) - Math.min(...indices) + 1, members.length);
  }
  assertReadable(nodes);
});
