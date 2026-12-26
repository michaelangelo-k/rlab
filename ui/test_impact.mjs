import test from "node:test";
import assert from "node:assert/strict";
import { network, impactView } from "./impact.js";

const link = (source_route, target_route, step = 0, overrides = {}) => ({
  protocol: "http1",
  timeout_ms: 60,
  max_attempts: 1,
  calls: [
    {
      source_route,
      target_route,
      step,
      count: 1,
      probability_ppm: 1000000,
      after_steps: [],
      scenario: "sale",
      ...overrides,
    },
  ],
});
function fixture(edges, routes = ["web.get", "phone.get"]) {
  return {
    graph: {
      edges,
      workload: routes.map((route) => ({
        route,
        scenario: "sale",
        min_rps: 20,
        max_rps: 40,
        deadline_ms: 190,
        start_ms: 0,
        end_ms: 1000,
      })),
    },
    report: { scenario: "sale", routes: { "db.get": { attempts: 30, failures: 2, p99_ms: 44 } } },
  };
}
const names = (model) => model.hops.map((x) => x.name);

test("one entry can have many paths without multiplying observed failures", () => {
  const net = network(
    fixture([
      link("web.get", "a.get"),
      link("web.get", "b.get", 1, {
        after_steps: [0],
        count: 4,
        probability_ppm: 250000,
      }),
      link("a.get", "db.get"),
      link("b.get", "db.get"),
      link("phone.get", "db.get"),
      link("ghost.get", "db.get", 0, { scenario: "quiet" }),
      link("never.get", "db.get", 0, { probability_ppm: 0 }),
    ]),
  );
  const view = impactView(net, "db.get", { mode: "entries", pick: "web.get" });
  assert.deepEqual(
    view.tabs.map((t) => t.count),
    [2, 3, 4, 0, 0],
  );
  assert.deepEqual(names(view), ["web.get", "a.get", "db.get"]);
  assert.equal(view.paths, "1 of 2");
  assert.equal(view.hops.at(-1).summary, "2 / 30");
  assert.equal(view.hops[0].summary, "—");
  assert.match(view.hops[0].note, /190 ms/);
  const next = impactView(net, "db.get", { mode: "entries", pick: "web.get", index: 1 });
  assert.deepEqual(names(next), ["web.get", "b.get", "db.get"]);
  assert.match(next.hops[1].note, /Step 2 ×4/);
  assert.match(next.hops[1].note, /after step 1/);
  assert.match(next.hops[1].note, /25%/);
  assert.match(next.hops[1].more, /Requires step 1 · a.get ×1/);
  assert.equal(next.hops.at(-1).summary, "2 / 30");
  assert.match(next.hops.at(-1).note, /60 ms/);
  assert.deepEqual(
    names(impactView(net, "web.get", { mode: "down", pick: "db.get", index: 1 })),
    names(next),
  );
});

test("direct neighbors exclude indirect routes and preserve distinct declarations", () => {
  const net = network(
    fixture([
      link("web.get", "db.get", 1),
      link("web.get", "db.get"),
      link("web.get", "cache.get", 2),
      link("cache.get", "db.get"),
    ]),
  );
  const view = impactView(net, "web.get", { mode: "calls", pick: "db.get" });
  assert.equal(view.paths, "1 of 2");
  assert.match(view.hops[1].note, /Step 1/);
  const all = impactView(net, "web.get", { mode: "down", pick: "db.get" });
  assert.equal(all.paths, "1 of 3");
  assert.equal(impactView(net, "db.get", { mode: "up", query: "cache" }).items.length, 1);
});

test("a malformed cycle cannot hang a preview or pretend to enumerate all paths", () => {
  const net = network(
    fixture([
      link("web.get", "a.get"),
      link("a.get", "b.get"),
      link("b.get", "a.get"),
      link("b.get", "db.get", 1),
    ]),
  );
  const view = impactView(net, "db.get", { mode: "entries" });
  assert.deepEqual(names(view), ["web.get", "a.get", "b.get", "db.get"]);
  assert.match(view.paths, /cycle/i);
});

test("a 2688-entry workload remains searchable beyond the displayed page", () => {
  const routes = Array.from({ length: 2688 }, (_, i) => "service" + i + ".get");
  const net = network(
    fixture(
      routes.map((r) => link(r, "db.get")),
      routes,
    ),
  );
  const view = impactView(net, "db.get");
  assert.equal(view.tabs[0].count, 2688);
  assert.ok(view.items.length <= 50);
  assert.deepEqual(names(impactView(net, "db.get", { query: "SERVICE2687" })), ["service2687.get", "db.get"]);
  assert.equal(impactView(net, "db.get", { query: "absent" }).hops.length, 0);
});

test("path selection avoids exponential expansion and handles repeated workload streams", () => {
  const edges = [];
  for (let i = 0; i < 20; i++)
    for (const step of [0, 1]) edges.push(link("s" + i + ".get", "s" + (i + 1) + ".get", step));
  const net = network(fixture(edges, ["s0.get", "s0.get"]));
  const view = impactView(net, "s20.get", { mode: "entries", index: 1048575 });
  assert.equal(view.tabs[0].count, 1);
  assert.equal(view.paths, "1,048,576 of 1,048,576");
  assert.match(view.hops[0].note, /2 streams/);
  assert.equal(view.hops.length, 21);
  for (const hop of view.hops.slice(1)) assert.match(hop.note, /Step 2/);
});
