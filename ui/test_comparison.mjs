import assert from "node:assert/strict";
import test from "node:test";
import { comparison } from "./instrument.js";

function recording(events = []) {
  const workload = [{ journey: "site.buy", rps: "50" }];
  const selected = { name: "sale", duration: "2s", workload, events };
  return {
    seed: "18446744073709551615",
    raw: { scene: { actors: [] }, scenarios: { scenarios: [selected] } },
    graph: { workload: [], edges: [] },
    resolved: { actors: [] },
    report: { routes: {}, peak_connections: {}, violations: {}, insufficient: [], inapplicable: [] },
  };
}

async function view(left, right, overrides = {}) {
  const meta = { scenario: "sale", engine: "1" };
  const delta = {
    before: meta,
    after: meta,
    same_workload: false,
    same_rules: true,
    same_fit: true,
    requests: { before: 100, after: 100 },
    failed_requests: { before: 0, after: 2 },
    routes: {},
    added_routes: [],
    removed_routes: [],
    resolved: [],
    introduced: [],
    ...overrides,
  };
  const runs = [
    { id: 0, name: "Before" },
    { id: 1, name: "After" },
  ];
  const root = { querySelector: () => ({}), querySelectorAll: () => [] };
  await comparison({
    query: (action) => (action === "open" ? left : delta),
    render: (_, model) => model,
    run: runs[1],
    before: 0,
    library: { runs },
    contents: right,
    root,
  });
  return root.innerHTML;
}

const delay = (city) => ({
  target: city + "-Seat-Database",
  at: "600ms",
  duration: "800ms",
  extra_ms: "18",
});

test("event-only workload change identifies each target and the half-open window in both directions", async () => {
  const plain = recording();
  const injected = recording(["Toronto", "Washington", "New-York", "Boston"].map(delay));
  const result = await view(plain, injected);
  assert.equal(result.same_workload, false);
  assert.equal(result.events_only, true);
  assert.equal(result.schedule.label, "Seat Database · 4 cities");
  assert.equal(result.schedule.targets, "Boston, New York, Toronto, Washington");
  assert.equal(result.schedule.right, "+18 ms");
  assert.match(result.schedule.right_note, /600–1,400 ms/);
  const reversed = await view(injected, plain);
  assert.equal(reversed.schedule.left, "+18 ms");
  assert.equal(reversed.schedule.right, "No events");
});

test("equal request totals do not establish matched inputs", async () => {
  const plain = recording(),
    after = recording([delay("Toronto")]);
  const mixed = structuredClone(after);
  mixed.raw.scenarios.scenarios[0].workload[0].journey = "site.refund";
  assert.equal((await view(plain, mixed)).events_only, false);
  assert.equal((await view(plain, { ...after, seed: "18446744073709551614" })).events_only, false);
  assert.equal((await view(plain, after, { same_fit: false })).events_only, false);
  assert.equal((await view(plain, after, { same_rules: false })).events_only, false);
  const extraScenario = structuredClone(after);
  extraScenario.raw.scenarios.scenarios.push({ name: "test", workload: [] });
  assert.equal((await view(plain, extraScenario)).events_only, false);
  const differentDeployment = structuredClone(after);
  differentDeployment.raw.scene.actors.push({ name: "extra" });
  assert.equal((await view(plain, differentDeployment)).events_only, false);
  const unknown = await view({ ...plain, raw: null }, after);
  assert.equal(unknown.events_only, false);
  assert.equal(unknown.schedule, null);
});

test("the highlighted database belongs to the failing operation, even when another city has a higher peak", async () => {
  const left = recording(),
    right = recording();
  const route = "New-York-Television-Licensing.Issue-License";
  for (const run of [left, right]) {
    run.report.routes[route] = { failures: 0, attempts: 100 };
    run.report.peak_connections = { "Atlanta-Rights-Database-0": 96, "New-York-Rights-Database-0": 92 };
    run.report.database_capacity = {
      "Atlanta-Rights-Database": { per_replica_limit: 96 },
      "New-York-Rights-Database": { per_replica_limit: 96 },
    };
    run.graph.edges = [
      { target: "Atlanta-Rights-Database", calls: [{ source_route: route, scenario: "quiet" }] },
      { target: "New-York-Rights-Database", calls: [{ source_route: route, scenario: "sale" }] },
    ];
  }
  right.report.routes[route].failures = 19;
  const model = await view(left, right, { routes: { [route]: { failures: { delta: 19 } } } });
  assert.equal(model.saturation.name, "New-York-Rights-Database-0");
  assert.equal(model.highlight.name, route);
  assert.equal(model.highlight.operation, "Issue license");
});

test("staggered windows retain their individual timings and effect range", async () => {
  const result = await view(
    recording(),
    recording([
      { ...delay("Toronto"), at: "0ms", duration: "1s", extra_ms: "2" },
      { ...delay("Toronto"), at: "1s", duration: "1s", extra_ms: "5" },
    ]),
  );
  assert.equal(result.schedule.right, "+2 to +5 ms");
  assert.equal(result.events.length, 2);
  assert.match(result.events[0].right, /0–1 s/);
  assert.match(result.events[1].right, /1–2 s/);
});
