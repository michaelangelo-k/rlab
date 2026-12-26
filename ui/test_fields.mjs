import assert from "node:assert/strict";
import test from "node:test";
import { add, blank, change, describe, label } from "./fields.js";

const actors = ["scene", "actors"];
const api = [...actors, 0];
const db = [...actors, 1];
const link = [...api, "connections", 0];
const scenario = ["scenarios", "scenarios", 0];
const journey = [...scenario, "journeys", 0];
const calls = [...journey, "calls"];
const rules = ["invariants", "invariants"];

function linked() {
  const tree = blank();
  add(tree, actors, "service");
  add(tree, actors, "postgres");
  add(tree, [...api, "connections"]);
  add(tree, [...scenario, "workload"]);
  add(tree, [...scenario, "journeys"]);
  add(tree, calls);
  add(tree, rules);
  return tree;
}

test("start empty and build a connected pair without entering identifiers", () => {
  assert.deepEqual(blank().scene, { actors: [] });
  assert.deepEqual(Object.keys(blank().scenarios), ["scenarios"]);
  const tree = linked();
  const [service, database] = tree.scene.actors;
  assert.equal(service.routes[0].protocol, "http1");
  assert.equal(service.connections[0].target, "db");
  assert.equal(service.connections[0].protocol, "postgres_simple");
  assert.equal(database.operations[0].protocol, "postgres_simple");
  assert.equal(service.routes[0].local_work_ms, "2");
  assert.equal(database.operations[0].local_work_ms, "5");
  assert.ok(!("latency_ms" in service.routes[0] || "latency_ms" in database.operations[0]));
  const [load] = tree.scenarios.scenarios;
  assert.equal(load.workload[0].journey, "api.get");
  assert.equal(load.journeys[0].entry, "api.get");
  assert.equal(load.journeys[0].calls[0].target, "db.read");
  const steps = describe(tree, [...calls, 0]).fields;
  assert.ok(steps.some((f) => f.key === "after") && !steps.some((f) => f.key === "start_after_ms"));
  assert.equal(tree.invariants.invariants[0].target, "api.get");
  assert.equal(label(tree, api), "api");
});

test("a rename follows exact references across documents and leaves siblings alone", () => {
  const tree = linked();
  add(tree, actors, "service");
  add(tree, [...scenario, "workload"]);
  change(tree, [...scenario, "workload", 1], "journey", "api2.get");
  add(tree, [...scenario, "events"]);
  change(tree, api, "name", "storefront");
  change(tree, [...api, "routes", 0], "endpoint_name", "show");
  change(tree, db, "name", "catalog");
  change(tree, [...db, "operations", 0], "operation_name", "price");
  const [load] = tree.scenarios.scenarios;
  assert.deepEqual(
    load.workload.map((w) => w.journey),
    ["storefront.show", "api2.get"],
  );
  assert.equal(load.journeys[0].entry, "storefront.show");
  assert.equal(load.events[0].target, "storefront");
  assert.equal(tree.invariants.invariants[0].target, "storefront.show");
  assert.equal(tree.scene.actors[0].connections[0].target, "catalog");
  assert.equal(load.journeys[0].calls[0].target, "catalog.price");
});

test("switches preserve bounds, precision and the distinct distribution shapes", () => {
  const tree = linked();
  const route = [...api, "routes", 0],
    stream = [...scenario, "workload", 0];
  const [service] = tree.scene.actors;
  change(tree, scenario, "seed", "18446744073709551615");
  change(tree, api, "$replicas", "range");
  assert.deepEqual(service.replicas, { min: "1", max: "2" });
  change(tree, [...api, "replicas"], "min", "2");
  change(tree, api, "$replicas", "fixed");
  assert.equal(service.replicas, "2");
  change(tree, route, "$local_work_ms", "linear");
  const profile = service.routes[0].local_work_ms;
  assert.equal(profile.interpolation, "linear");
  assert.deepEqual(
    profile.points.map((p) => p.percentile),
    ["p0", "p100"],
  );
  change(tree, [...route, "local_work_ms", "points", 1], "value", "12");
  add(tree, [...route, "local_work_ms", "points"]);
  change(tree, route, "$local_work_ms", "discrete");
  assert.deepEqual(service.routes[0].local_work_ms, {
    points: [
      { percentile: "p100", value: "12" },
      { percentile: "p50", value: "12" },
    ],
  });
  change(tree, link, "$network_ms", "discrete");
  change(tree, stream, "$rps", "discrete");
  assert.equal("window" in service.connections[0].network_ms, false);
  assert.equal(tree.scenarios.scenarios[0].workload[0].rps.window, "1s");
  assert.equal(tree.scenarios.scenarios[0].seed, "18446744073709551615");
  assert.ok(!JSON.stringify(tree).includes("$"));
});

test("timing input changes never relabel local work as an observation or invent measurements", () => {
  const tree = linked();
  for (const [path, row] of [
    [[...api, "routes", 0], tree.scene.actors[0].routes[0]],
    [[...db, "operations", 0], tree.scene.actors[1].operations[0]],
  ]) {
    const timing = () => describe(tree, path).fields.find((f) => f.key === "$timing");
    assert.equal(timing().value, "local_work");
    change(tree, path, "$timing", "measured_response");
    assert.equal(timing().value, "measured_response");
    assert.equal(row.latency_ms, "");
    assert.ok(!("local_work_ms" in row));
    change(tree, path, "latency_ms", "23");
    assert.equal(row.latency_ms, "23");
    change(tree, path, "$latency_ms", "histogram");
    assert.deepEqual(row.latency_ms, { histogram: [] });
    const measure = [...path, "latency_ms"];
    change(tree, measure, "boundary", "handler");
    const bin = add(tree, [...measure, "histogram"]);
    change(tree, bin, "value", "25");
    change(tree, bin, "count", "18446744073709551615");
    assert.deepEqual(row.latency_ms, {
      boundary: "handler",
      histogram: [{ value: "25", count: "18446744073709551615" }],
    });
    assert.ok(!describe(tree, measure).fields.some((f) => f.key === "interpolation"));
    change(tree, path, "$latency_ms", "percentiles");
    assert.deepEqual(row.latency_ms, { boundary: "handler", points: [] });
    const point = add(tree, [...measure, "points"]);
    change(tree, point, "percentile", "p99");
    change(tree, point, "value", "17");
    change(tree, measure, "interpolation", "power");
    assert.deepEqual(row.latency_ms, {
      boundary: "handler",
      interpolation: "power",
      points: [{ percentile: "p99", value: "17" }],
    });
    change(tree, path, "$timing", "local_work");
    assert.ok(!("latency_ms" in row));
    assert.equal(row.local_work_ms, "");
  }
});

test("the calibration baseline follows scenario renames without changing trials or sparse measurements", () => {
  const tree = linked();
  const route = [...api, "routes", 0];
  const [service] = tree.scene.actors;
  change(tree, route, "$timing", "measured_response");
  service.routes[0].latency_ms = { p50: "10", p99: "50", boundary: "client" };
  tree.scenarios.calibration = {
    baseline: "load",
    seeds: ["18446744073709551615"],
    lead_percent: ["0", "50"],
  };
  const before = structuredClone(tree);
  const fields = describe(tree, [...route, "latency_ms"]).fields;
  assert.equal(fields.find((f) => f.key === "p99").value, "50");
  assert.equal(fields.find((f) => f.key === "boundary").value, "client");
  assert.deepEqual(tree, before);
  change(tree, scenario, "name", "steady");
  assert.deepEqual(tree.scenarios.calibration, { ...before.scenarios.calibration, baseline: "steady" });
  add(tree, ["scenarios", "scenarios"]);
  change(tree, scenario, "$baseline", "load");
  assert.deepEqual(tree.scenarios.calibration, before.scenarios.calibration);
  change(tree, scenario, "$baseline", "");
  assert.deepEqual(tree.scenarios.calibration, {
    seeds: ["18446744073709551615"],
    lead_percent: ["0", "50"],
  });
  change(tree, scenario, "$seeds", "21, 18446744073709551615");
  assert.deepEqual(tree.scenarios.calibration.seeds, ["21", "18446744073709551615"]);
  const stream = [...scenario, "workload", 0];
  const deadline = () => describe(tree, stream).fields.find((f) => f.key === "deadline_ms");
  assert.ok(!deadline().optional);
  change(tree, journey, "alias", "page");
  change(tree, stream, "journey", "page");
  assert.ok(!deadline().optional);
  change(tree, route, "$timing", "local_work");
  assert.ok(deadline().optional);
});

test("invariant and event alternatives drop incompatible threshold and effect keys", () => {
  const tree = linked();
  const path = [...rules, 0];
  const rule = tree.invariants.invariants[0];
  change(tree, path, "metric", "success_rate");
  assert.equal(rule.min, "99.9%");
  assert.ok(!("percentile" in rule || "max" in rule));
  change(tree, path, "metric", "failures");
  assert.equal(rule.max, "0");
  assert.ok(!("min" in rule));
  change(tree, path, "max", "18446744073709551615");
  change(tree, path, "metric", "attempts");
  assert.equal(rule.max, "18446744073709551615");
  change(tree, path, "metric", "latency");
  assert.equal(rule.max, "250ms");
  assert.equal(rule.percentile, "99");
  const event = add(tree, [...scenario, "events"]);
  for (const effect of ["latency_multiplier", "unavailable_replicas", "workers", "extra_ms"]) {
    change(tree, event, "$effect", effect);
    const { target, at, duration, ...active } = tree.scenarios.scenarios[0].events[0];
    assert.deepEqual(Object.keys(active), [effect]);
  }
});

test("aliases and prerequisites resolve in their own scopes, including forward references", () => {
  const tree = linked();
  add(tree, calls);
  change(tree, journey, "alias", "buy");
  change(tree, [...scenario, "workload", 0], "journey", "buy");
  change(tree, [...calls, 1], "id", "reserve");
  change(tree, [...calls, 0], "after", ["reserve"]);
  const [load] = tree.scenarios.scenarios;
  const copy = structuredClone(load);
  tree.scenarios.scenarios.push(copy);
  change(tree, journey, "alias", "purchase");
  assert.equal(load.workload[0].journey, "purchase");
  change(tree, journey, "alias", "");
  assert.equal(load.workload[0].journey, "api.get");
  assert.equal(copy.workload[0].journey, "buy");
  change(tree, [...calls, 1], "id", "hold");
  const [step] = load.journeys[0].calls;
  assert.deepEqual(step.after, ["hold"]);
  assert.deepEqual(copy.journeys[0].calls[0].after, ["reserve"]);
  assert.throws(() => change(tree, [...calls, 1], "id", ""), /prerequisites/);
  change(tree, [...calls, 0], "after", []);
  assert.ok(!("after" in step));
});

test("inspecting defaults leaves omissions and explicit zeros untouched", () => {
  const tree = linked(),
    pool = [...link, "pool"];
  const before = structuredClone(tree);
  const fields = describe(tree, pool).fields;
  assert.equal(fields.find((f) => f.key === "acquire_timeout_ms").placeholder, "100");
  assert.ok(!fields.some((f) => f.key === "idle_eviction"));
  assert.deepEqual(tree, before);
  change(tree, link, "dns_ttl_ms", "0");
  change(tree, link, "propagate_deadline", "false");
  change(tree, pool, "idle_timeout_ms", "10");
  assert.ok(describe(tree, pool).fields.some((f) => f.key === "idle_eviction"));
  change(tree, pool, "idle_eviction", "all");
  change(tree, pool, "idle_timeout_ms", "");
  const [connection] = tree.scene.actors[0].connections;
  assert.deepEqual(connection.pool, { size: "8" });
  assert.equal(connection.dns_ttl_ms, "0");
  assert.equal(connection.propagate_deadline, "false");
  change(tree, link, "dns_ttl_ms", "");
  assert.ok(!("dns_ttl_ms" in connection));
});

test("repair incomplete inputs and preserve unresolved references until corrected", () => {
  const tree = blank();
  assert.throws(() => add(tree, [...scenario, "workload"]), /service/);
  assert.deepEqual(tree.scenarios.scenarios[0].workload, []);
  add(tree, actors);
  tree.scene.actors[0].replicas = { max: "5" };
  change(tree, api, "$replicas", "fixed");
  assert.equal(tree.scene.actors[0].replicas, "1");
  const rule = add(tree, rules);
  change(tree, rule, "metric", "constructor");
  const metric = describe(tree, rule).fields.find((field) => field.key === "metric");
  assert.equal(metric.value, "constructor");
  change(tree, rule, "metric", "attempts");
  assert.equal(tree.invariants.invariants[0].max, "1000");
});

test("connections choose the receiving protocol, calls only list connected actions", () => {
  const tree = linked();
  add(tree, actors);
  add(tree, [...api, "routes"]);
  change(tree, link, "target", "api");
  const target = () => describe(tree, [...calls, 0]).fields.find((f) => f.key === "target");
  assert.deepEqual(target().options, ["api.get2"]);
  assert.equal(target().value, "db.read");
  assert.equal(tree.scene.actors[0].connections[0].protocol, "http1");
  change(tree, link, "target", "db");
  assert.deepEqual(target().options, ["db.read"]);
  assert.equal(tree.scene.actors[0].connections[0].protocol, "postgres_simple");
});
