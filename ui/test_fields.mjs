import "./schema_for_test.mjs";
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
  change(tree, api, "$replicas", "range");
  assert.deepEqual(service.replicas, { min: "1", max: "2" });
  change(tree, [...api, "replicas"], "min", "2");
  change(tree, api, "$replicas", "fixed");
  assert.equal(service.replicas, "2");
  change(tree, link, "$network_ms", "discrete");
  change(tree, stream, "$rps", "discrete");
  assert.equal("window" in service.connections[0].network_ms, false);
  assert.equal(tree.scenarios.scenarios[0].workload[0].rps.window, "1s");
  assert.ok(!JSON.stringify(tree).includes("$"));
});

test("accept a sparse set of user supplied percentiles, including fractional ranks", () => {
  const tree = linked();
  const measure = [...api, "routes", 0, "latency_ms"];
  for (const [rank, duration] of [
    ["p89", "52.009"],
    ["p99.99", "119"],
  ]) {
    change(tree, measure, "$percentile", rank);
    change(tree, measure, rank, duration);
    assert.equal(describe(tree, measure).fields.find((f) => f.key === rank).value, duration);
  }
  assert.deepEqual(tree.scene.actors[0].routes[0].latency_ms, { p89: "52.009", "p99.99": "119" });
  assert.throws(() => change(tree, measure, "$percentile", "p89"));
  change(tree, measure, "p89", "");
  assert.deepEqual(tree.scene.actors[0].routes[0].latency_ms, { "p99.99": "119" });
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

test("every new entity gets a durable ID unique to its own scope", () => {
  const tree = linked();
  const routes = [...api, "routes"];
  const operations = [...db, "operations"];
  const streams = [...scenario, "workload"];
  const lists = [actors, routes, operations, calls, streams];
  const ids = () => lists.map((path) => path.reduce((v, k) => v[k], tree).map((v) => v.id));
  const initial = ids();
  for (const id of initial.flat()) assert.match(id, /^[A-Za-z0-9_-]+$/);
  for (const path of lists) {
    add(tree, path);
    const field = describe(tree, [...path, 0]).fields.find((f) => f.key === "id");
    assert.ok(field && !field.optional);
    assert.throws(() => change(tree, [...path, 0], "id", ""), /ID/);
  }
  for (const pair of ids()) assert.equal(new Set(pair).size, pair.length);
  const old = ids();
  change(tree, api, "name", "storefront");
  change(tree, [...routes, 0], "endpoint_name", "get_item");
  change(tree, [...operations, 0], "operation_name", "read_item");
  assert.deepEqual(ids(), old);
});

test("a second protocol can reach the same peer without inventing response measurements", () => {
  const tree = blank(),
    actors = ["scene", "actors"];
  const api = add(tree, actors),
    mixed = add(tree, actors);
  add(tree, [...mixed, "operations"]);
  const link = [...api, "connections"];
  add(tree, link, "api2");
  add(tree, link, "api2");
  const [a, b] = tree.scene.actors;
  assert.ok(!("type" in b));
  assert.deepEqual(b.routes[0].latency_ms, {});
  assert.deepEqual(b.operations[0].latency_ms, {});
  assert.deepEqual(
    a.connections.map((c) => c.protocol),
    ["http1", "postgres_simple"],
  );
  assert.ok(
    describe(tree, [...link, 0])
      .fields.find((f) => f.key === "balance")
      .options.includes("least_outstanding_requests"),
  );
});
