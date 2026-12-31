import assert from "node:assert/strict";
import test from "node:test";
import { planMap, neighborhood, adjacent, mapDraft } from "./layout.js";

const service = (name, ...targets) => ({
  name,
  connections: targets.map((target) => ({ target, protocol: "http1" })),
});

test("a single service has its own identity without requiring a connection", () => {
  const { devices, wires } = planMap([service("gateway")], 0);
  assert.equal(devices.length, 1);
  assert.equal(devices[0].name, "gateway");
  assert.equal(devices[0].note, "1 replica");
  assert.equal(devices[0].selected, true);
  assert.deepEqual(wires, []);
});

test("fitting a long chain packs every actor and keeps ports on their own faces", () => {
  const actors = Array.from({ length: 782 }, (_, i) =>
    i === 781 ? service("s781") : service("s" + i, "s" + (i + 1)),
  );
  const all = planMap(actors, 577, false);
  const width = Math.max(...all.devices.map((d) => d.x));
  const height = Math.max(...all.devices.map((d) => d.y));
  assert.ok(width / height > 1 && width / height < 2);
  assert.equal(new Set(all.devices.map((d) => d.x + ":" + d.y)).size, 782);
  assert.deepEqual(
    all.wires.map((w) => [w.source, w.target]),
    actors.slice(1).map((_, i) => [i, i + 1]),
  );
  const focused = planMap(actors, 577, true);
  assert.deepEqual(
    focused.devices.map((d) => d.id),
    [576, 577, 578],
  );
  const [a, b] = focused.devices;
  assert.ok(focused.wires[0].path.startsWith(`M${a.x + 70} ${a.y}`));
  assert.ok(focused.wires[0].path.endsWith(` ${b.x - 70} ${b.y}`));
});

test("isolated demand aligns aliases and sums simultaneous rates only", () => {
  const actors = Array.from({ length: 64 }, (_, i) => service("s" + i));
  actors[42].routes = [
    { endpoint_name: "get", latency_ms: { p89: "1", p100: "2" } },
    { endpoint_name: "post", latency_ms: { p99: "19" } },
  ];
  const scenario = {
    name: "test",
    duration: "4s",
    journeys: [{ entry: "s42.get", alias: "read" }],
    workload: [
      { journey: "read", duration: "2s", rps: "10" },
      { journey: "s42.get", start: "1s", duration: "1s", rps: "20" },
      { journey: "s42.post", start: "2s", rps: "19" },
      { journey: "s0.get", rps: "500" },
    ],
  };
  const plan = () => mapDraft(planMap(actors, 42, true), actors, scenario, [{ target: "s42.post" }]);
  const { demand } = plan();
  assert.equal(demand.load.peak, 30);
  assert.deepEqual(demand.load.steps, [
    { at: 0, rate: 10 },
    { at: 1000, rate: 30 },
    { at: 2000, rate: 19 },
    { at: 4000, rate: 0 },
  ]);
  assert.deepEqual(
    demand.rows.map((r) => [r.load.peak, r.rules]),
    [
      [30, 0],
      [19, 1],
    ],
  );
  assert.deepEqual(
    demand.rows.map((r) => [r.timing, r.value]),
    [
      ["Response time", "2 percentiles"],
      ["Response time", "1 percentiles"],
    ],
  );
  scenario.workload[2].rps = { window: "1s", points: [{ percentile: "p100", value: "30" }] };
  assert.equal(plan().demand.load.note, "Variable rate");
  assert.equal(plan().demand.rows[0].load.peak, 30);
  assert.equal(mapDraft(planMap(actors, 42), actors, scenario, []).demand, null);
});

test("the selected database shows both callers to its left, in original actor coordinates", () => {
  const catalog = { operations: [{}], name: "catalog", max_connections: "400" };
  const callers = ["search", "checkout"].map((name) => ({
    ...service(name),
    connections: [{ target: "catalog", protocol: "postgres_simple" }],
  }));
  callers[0].replicas = { min: "8", max: "18" };
  const actors = [catalog, service("other"), ...callers];
  const { devices, wires } = planMap(actors, 0, true);
  const byId = new Map(devices.map((device) => [device.id, device]));
  assert.deepEqual([...byId.keys()].sort(), [0, 2, 3]);
  assert.deepEqual(
    wires.map((w) => [w.source, w.target, w.protocol]),
    [
      [2, 0, "postgres_simple"],
      [3, 0, "postgres_simple"],
    ],
  );
  assert.equal(byId.get(2).note, "8–18 replicas");
  assert.ok(byId.get(2).x < byId.get(0).x && byId.get(3).x < byId.get(0).x);
  assert.ok(Math.abs(byId.get(2).y - byId.get(3).y) >= 120);
});

test("fit includes a wide fan-out and isolates without burying any of the 120 devices", () => {
  const names = Array.from({ length: 119 }, (_, i) => "shard_" + i);
  const actors = [service("feed", ...names.slice(0, 100)), ...names.map((name) => service(name))];
  const { devices, wires } = planMap(actors, 0, false);
  assert.equal(wires.length, 100);
  assert.equal(devices.length, 120);
  for (const a of devices) {
    for (const b of devices) {
      if (a !== b) assert.ok(Math.abs(a.x - b.x) >= 150 || Math.abs(a.y - b.y) >= 120);
    }
  }
});

test("cycles and self-calls survive while an unfinished destination has no invented endpoint", () => {
  const { wires } = planMap([service("a", "a", "b", "missing"), service("b", "a")], 1, false);
  assert.deepEqual(
    wires.map((w) => [w.source, w.target]),
    [
      [0, 0],
      [0, 1],
      [1, 0],
    ],
  );
});

test("the centered caller of four destinations serializes to Blood's unsigned device coordinates", () => {
  const names = ["catalog", "index", "synonyms", "visibility"];
  const { devices } = planMap([service("search", ...names), ...names.map((n) => service(n))], 0, true);
  assert.equal(devices.length, 5);
  for (const { x, y } of devices) {
    assert.ok(Number.isSafeInteger(x) && x >= 0);
    assert.ok(Number.isSafeInteger(y) && y >= 0);
  }
});

test("focus on one of 320 services retains the correct callers and targets among 640 links", () => {
  const actors = Array.from({ length: 320 }, (_, i) =>
    service("app_" + i, "app_" + ((i + 20) % 320), "app_" + ((i + 41) % 320)),
  );
  const all = planMap(actors, 20, false);
  assert.equal(all.devices.length, 320);
  assert.equal(all.wires.length, 640);
  const local = planMap(actors, 20, true);
  assert.deepEqual(
    local.devices.map((d) => d.id).sort((a, b) => a - b),
    [0, 20, 40, 61, 299],
  );
  assert.deepEqual(
    local.wires.map((w) => [w.source, w.target]),
    [
      [0, 20],
      [20, 40],
      [20, 61],
      [299, 20],
    ],
  );
});

test("the overview names direct callers and destinations separately even with unfinished edits", () => {
  const actors = [
    service("entry", "cart", "cart", "typo"),
    service("cart", "price", "catalog"),
    service("price", "catalog", "cart"),
    service("catalog"),
    service("other", "price"),
  ];
  for (const local of [false, true]) {
    const { callers, targets } = neighborhood(planMap(actors, 1, local), 1);
    assert.deepEqual([...callers].sort(), [0, 2]);
    assert.deepEqual([...targets].sort(), [2, 3]);
  }
});

test("arrow navigation stays in the same row or column where possible", () => {
  const devices = [
    { id: 8, x: 0, y: 1 },
    { id: 3, x: 1, y: 1 },
    { id: 6, x: 1, y: 0 },
    { id: 10, x: 1, y: 2 },
    { id: 7, x: 2, y: 0 },
  ];
  assert.equal(adjacent(devices, 3, "ArrowUp"), 6);
  assert.equal(adjacent(devices, 3, "ArrowDown"), 10);
  assert.equal(adjacent(devices, 3, "ArrowLeft"), 8);
  assert.equal(adjacent(devices, 3, "ArrowRight"), 7);
  assert.equal(adjacent(devices, 8, "ArrowLeft"), 8);
});

test("every supported duration unit projects to the same millisecond axis", async () => {
  const { ms } = await import("./layout.js");
  assert.deepEqual(
    ["4000us", "4000µs", "10ns", "1ps", "1h", "4ms", "0.004s"].map(ms),
    [4, 4, 0.00001, 0.000000001, 3600000, 4, 4],
  );
});

test("duration drag stays in a sub-millisecond scenario, including its last picosecond", async () => {
  const { durationPs, asMs, dragRange } = await import("./timing.js");
  const total = durationPs("250us");
  assert.deepEqual(dragRange(total, 0.8, 0.2).map(asMs), ["0.05", "0.15"]);
  assert.deepEqual(dragRange(total, 0.25, 1).map(asMs), ["0.0625", "0.1875"]);
  assert.deepEqual(dragRange(1n, 1, 0.9).map(asMs), ["0", "0.000000001"]);
});

test("the WebAssembly boundary preserves fractional time, pagination and readings", async () => {
  const { drawing } = await import("./timing.js");
  assert.deepEqual(JSON.parse(drawing(16, { end: 10, p99_ms: 0.125 })), { end: 10, p99_ps: 125000000 });
  assert.deepEqual(JSON.parse(drawing(7, { tick: 4.75, step: 0.25, values: [0.125] })), {
    tick_ps: 4750000000,
    step_ps: 250000000,
    values: [0.125],
  });
});

test("duration exponents project to integral coordinates without a floating-point conversion", async () => {
  const { durationPs } = await import("./timing.js");
  assert.equal(durationPs("4E3us"), 4000000000n);
  assert.equal(durationPs("1e-9ms"), 1n);
  assert.equal(durationPs("0.001us"), 1000n);
  assert.equal(durationPs("1e-3ps"), null);
  assert.equal(durationPs("1e1000000ms"), null);
});
