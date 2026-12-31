import assert from "node:assert/strict";
import test from "node:test";
import { comparison } from "./instrument.js";
import { indexEvidence, pairedCheck, pairedOverview } from "./evidence.js";

function recording(events = []) {
  const workload = [{ journey: "site.buy", rps: "50" }];
  const selected = { name: "sale", duration: "2s", workload, events };
  return {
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
    matched: false,
    qualification: "Different traffic or events",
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
    checks: [],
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
  assert.equal(result.matched, false);
  assert.equal(result.qualification, "Different traffic or events");
  assert.equal(result.schedule.label, "Events · 4 services");
  assert.equal(
    result.schedule.targets,
    ["Toronto", "Washington", "New-York", "Boston"]
      .map(delay)
      .map((e) => e.target)
      .sort()
      .join(", "),
  );
  assert.equal(result.schedule.right, "+18 ms");
  assert.match(result.schedule.right_note, /600–1,400 ms/);
  const reversed = await view(injected, plain);
  assert.equal(reversed.schedule.left, "+18 ms");
  assert.equal(reversed.schedule.right, "No events");
});

test("equal request totals do not establish matched inputs", async () => {
  const plain = recording(),
    after = recording([delay("Toronto")]);
  const result = await view(plain, after, {
    same_workload: true,
    matched: false,
    qualification: "Different fitted timings",
  });
  assert.equal(result.matched, false);
  assert.equal(result.qualification, "Different fitted timings");
  const unknown = await view({ ...plain, raw: null }, after);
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
  assert.equal(model.highlight.operation, "Issue-License");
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

test("the engine decides whether a check failed, lacks evidence or disappeared", async () => {
  const a = recording(),
    b = recording();
  const before = "user.pay old.submit",
    after = "user.pay app.submit";
  const evidence = { first_ms: 5, occurrences: 1, evidence: "1 of 5 failed" };
  b.report.violations[after] = evidence;
  const check = {
    key: after,
    before_key: before,
    after_key: after,
    before: "insufficient",
    after: "failed",
    change: "insufficient",
  };
  const show = async (item) => (await view(a, b, { same_workload: true, checks: [item] })).warnings[0];
  const insufficient = await show(check);
  assert.equal(insufficient.value, "Insufficient evidence");
  assert.match(insufficient.note, /Baseline · Insufficient/);
  assert.match(insufficient.note, /1 of 5 failed/);
  assert.equal((await show({ ...check, before: "passed", change: "introduced" })).value, "Introduced");
  a.report.violations[before] = evidence;
  assert.equal((await show({ ...check, before: "failed", change: "still_failing" })).value, "Still failing");
  const gone = await show({
    ...check,
    key: before,
    after_key: null,
    before: "failed",
    after: "missing",
    change: "removed",
  });
  assert.equal(gone.value, "Check removed");
  assert.match(gone.note, /Baseline · Failed/);
  assert.match(gone.note, /Selected · Missing/);
});

test("comparison follows the same operation and PostgreSQL replica through renaming", async () => {
  const a = recording(),
    b = recording();
  for (const [run, service, op, failures] of [
    [a, "old", "get", 0],
    [b, "new", "read", 1],
  ]) {
    run.resolved.actors = [
      { id: "store", name: service, operations: [{ id: "r", operation_name: op }], workers: 4 },
    ];
    run.report.routes[service + "." + op] = { failures, attempts: 9 };
    run.report.peak_connections[service + "-0"] = 4;
  }
  const result = await view(a, b, {
    same_workload: true,
    routes: {
      "new.read": { before_name: "old.get", after_name: "new.read", failures: { delta: 1 } },
    },
  });
  assert.equal(result.highlight.left.attempts, 9);
  assert.equal(result.highlight.right.failures, 1);
  assert.equal(result.saturation.left.open, 4);
  assert.equal(result.saturation.right.open, 4);
  assert.equal(result.setting_count, 0);
});

test("removed routes still show their baseline totals", async () => {
  const before = recording();
  before.report.routes["old.get"] = { failures: 1, attempts: 9 };
  const model = await view(before, recording(), { removed_routes: ["old.get"] });
  assert.equal(model.routes[0].left.attempts, 9);
  assert.equal(model.routes[0].right, null);
});

test("reusing a route label cannot turn a downstream failure into a traffic entry", async () => {
  const a = recording(),
    b = recording();
  a.graph.workload = [{ id: "buyer", route: "red.get", route_id: "live.get" }];
  b.graph.workload = [{ id: "buyer", route: "green.get", route_id: "live.get" }];
  a.report.routes = {
    "red.get": { failures: 0, attempts: 9 },
    "green.get": { failures: 0, attempts: 90 },
  };
  b.report.routes = {
    "red.get": { failures: 9, attempts: 90 },
    "green.get": { failures: 1, attempts: 9 },
  };
  const model = await view(a, b, {
    same_workload: true,
    routes: {
      "green.get": { route_id: "live.get", before_name: "red.get", failures: { delta: 1 } },
      "red.get": { route_id: "store.get", before_name: "green.get", failures: { delta: 9 } },
    },
  });
  assert.equal(model.highlight.name, "green.get");
});

test("paired latency shows both values and only links the selected witness", () => {
  const contents = recording();
  contents.graph.nodes = [{ route_ids: ["a.b"], routes: ["site.buy"] }];
  const rule = { check: { latency: [990000000000, 40000000000] }, window: 500000000000 };
  contents.raw.invariants = { invariants: [{ name: "pay", percentile: "99", max: "40ms", window: "500ms" }] };
  Object.assign(contents.report, {
    scenario: "sale",
    routes: { "site.buy": { reasons: {} } },
    objectives: { pay: { route_id: "a.b", rule } },
    paired: { selected: "a" },
  });
  const check = {
    name: "pay",
    witness: "b",
    method: "replay",
    status: "regression",
    before: { latency_ms: 20 },
    after: { latency_ms: 61, start_ms: 500, end_ms: 1000 },
  };
  const result = pairedCheck(contents, check);
  assert.equal(result.summary, "p99 latency ≤ 40ms · sale · 500–1,000 ms");
  assert.deepEqual(
    result.bars.map((bar) => bar.value),
    [20, 61],
  );
  assert.equal(result.inspect, false);
  assert.equal(pairedCheck(contents, { ...check, witness: "a" }).inspect, true);
  contents.report.calibration = {
    selected_run: 0,
    runs: [
      { id: "a", pattern: "steady", model: 0, repetition: 1 },
      { id: "b", pattern: "bursty", model: 1, repetition: 2 },
    ],
  };
  assert.ok(pairedCheck(contents, check).facts.some((f) => f.right.includes("Bursty · Run 3 · Model 2")));
  rule.check = { success: 999999 };
  const unknown = pairedCheck(contents, { name: "pay", method: "evidence", status: "inconclusive" });
  assert.equal(unknown.verdict, "Inconclusive");
  assert.match(unknown.summary, /99\.9999%/);
  assert.deepEqual(unknown.bars, []);
});

test("findings locate a replica and a route even when labels end with a number", () => {
  const graph = {
    nodes: [
      { actor_id: "live", id: "red", route_ids: ["live.buy"], routes: ["red.submit-2"] },
      { actor_id: "other", id: "red-0", route_ids: ["other.buy"], routes: ["red-0.submit-2"] },
    ],
  };
  const report = {
    objectives: {},
    violations: {
      "worker_utilization red-0": { subject: { worker: ["live", 0] } },
      "database_pools_fit_capacity red-0": { subject: { capacity: "other" } },
      "latency_below_timeout red-0.submit-2": { subject: { deadline: "other.buy" } },
    },
  };
  const { targets } = indexEvidence({ graph, report });
  assert.deepEqual(targets.get("worker_utilization red-0"), { service: "red" });
  assert.deepEqual(targets.get("database_pools_fit_capacity red-0"), { service: "red-0" });
  assert.deepEqual(targets.get("latency_below_timeout red-0.submit-2"), {
    service: "red-0",
    route: "red-0.submit-2",
  });
});

test("the pinned overview distinguishes observations, exclusions and evidence gaps", () => {
  const report = {
    objectives: { pay: { key: "user.pay checkout" } },
    paired: {
      checks: [{ name: "pay", status: "excluded" }],
      comparison: [{ key: "user.pay checkout", change: "passed" }],
    },
  };
  assert.equal(pairedOverview(report).label, "Route regressions excluded");
  report.paired.checks[0].status = "no_regression_observed";
  assert.equal(pairedOverview(report).label, "No regression observed");
  report.paired.checks[0].status = "inconclusive";
  assert.equal(pairedOverview(report).label, "1 inconclusive");
  report.paired.checks[0].status = "excluded";
  report.paired.comparison.push({
    key: "database_pools_fit_capacity store",
    change: "introduced",
    before: "passed",
    after: "failed",
  });
  const overview = pairedOverview(report);
  assert.equal(overview.label, "1 new finding");
  assert.equal(overview.alert, true);
  assert.equal(overview.builtins.length, 1);
  report.paired.checks = [];
  report.paired.comparison = [];
  assert.equal(pairedOverview(report).label, "No route objectives");
});

test("the matched timeline leaves empty intervals visible", () => {
  const contents = {
    graph: { nodes: [{ routes: ["api.get"], route_ids: ["api.get"] }], workload: [] },
    report: {
      objectives: { get: { route_id: "api.get", rule: { check: { success: 999000 } } } },
      routes: { "api.get": { reasons: {} } },
      scenario: "load",
      paired: { selected: "a" },
    },
  };
  const check = {
    name: "get",
    status: "regression",
    method: "replay",
    witness: "a",
    before: { attempts: 4000, failures: 0 },
    after: { attempts: 4000, failures: 324, start_ms: 1000, end_ms: 2000 },
    timeline: [
      {
        start_ms: 0,
        end_ms: 1000,
        before_attempts: 0,
        after_attempts: 0,
        before_failures: 0,
        after_failures: 0,
      },
      {
        start_ms: 1000,
        end_ms: 2000,
        before_attempts: 4000,
        after_attempts: 4000,
        before_failures: 0,
        after_failures: 324,
      },
    ],
  };
  Object.assign(check, {
    observed_runs: 12,
    regressions: 1,
    targeted_regressions: 1,
    recovered_runs: 0,
    worsened_runs: 1,
    insufficient_runs: 0,
  });
  contents.report.calibration = { omitted_routes: ["other"], runs: [] };
  const { bars, facts } = pairedCheck(contents, check);
  assert.match(facts.find((r) => r.label === "Regressions").right, /0 representative · 1 targeted/);
  assert.match(facts.find((r) => r.label === "Scope").right, /other/);
  assert.equal(bars[2].caption, "No attempts");
  assert.equal(bars[5].value, 324);
  assert.match(bars[5].name, /1,000–2,000 ms/);
});

test("censored evidence follows the route identity and does not contaminate another check", () => {
  const graph = { nodes: [{ id: "S", actor_id: "s", route_ids: ["a", "b"], routes: ["get", "put"] }] };
  const report = {
    objectives: Object.fromEntries(
      ["a", "b"].map((key) => [key, { key, route_id: key, windows: [{ outcome: "passed" }] }]),
    ),
    gaps: [{ censored_route: { actor: "s", route: "a" } }],
    violations: {},
  };
  const { definitions } = indexEvidence({ graph, report });
  assert.deepEqual(definitions.get("b").gaps, []);
  assert.deepEqual(definitions.get("a").gaps, ["Censored response times affect get."]);
});

test("events on the same actor with distinct fractional starts remain separate", async () => {
  const early = { ...delay("db"), at: "100us", duration: "100us" };
  const later = { ...early, at: "300µs" };
  const result = await view(recording(), recording([early, later]));
  assert.equal(result.events.length, 2);
  assert.match(result.events[0].right, /0.1–0.2 ms/);
  assert.match(result.events[1].right, /0.3–0.4 ms/);
});

test("offsetting failures and recoveries stay visible with their affected windows", async () => {
  const overlap = await view(recording(), recording(), {
    matched: true,
    failed_requests: { before: 5, after: 5 },
    new_failures: 3,
    recoveries: 3,
    window_changes: [
      { key: "availability", start_ms: 0.125, end_ms: 0.25, change: "introduced" },
      { key: "availability", start_ms: 0.25, end_ms: 0.375, change: "resolved" },
    ],
  });
  assert.equal(overlap.new_failures, 3);
  assert.equal(overlap.recoveries, 3);
  assert.deepEqual(
    overlap.windows.map((w) => [w.label, w.note, w.value]),
    [
      ["availability", "0.125–0.25 ms", "Introduced"],
      ["availability", "0.25–0.375 ms", "Resolved"],
    ],
  );
  assert.equal((await view(recording(), recording())).new_failures, null);
});
