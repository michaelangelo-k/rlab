// The editor works on the three input documents, never the resolved replay graph.
// Scalar leaves stay strings all the way to the codec, including unsigned 64-bit values.
const at = (tree, path) => path.reduce((row, key) => row?.[key], tree);
const parent = (tree, path) => at(tree, path.slice(0, -1));
const record = (value) => value != null && typeof value === "object" && !Array.isArray(value);
const kind = (path) => (typeof path.at(-1) === "number" ? path.at(-2) : path.at(-1));
const actors = (tree) => tree.scene.actors ?? [];
const scenarios = (tree) => tree.scenarios.scenarios ?? [];
const rules = (tree) => tree.invariants.invariants ?? [];
let schema, effects, metrics;
export function configure(fields) {
  schema = fields;
  effects = fields.events.filter((f) => f.condition === "effect").map((f) => f.key);
  metrics = fields.objective.find((f) => f.key === "metric").choices;
}
const defaultProtocol = (group) => schema[group].find((f) => f.key === "protocol").choices[0];
const actorFor = (tree, route) => actors(tree).find((a) => a.name === route?.split(".")[0]);
const names = (rows, key = "name") => rows.map((row) => row[key]).filter(Boolean);
const effectOf = (event) => effects.find((key) => key in event);
const fieldsOf = (name) =>
  ({
    latency: { percentile: "99", max: "250ms" },
    success_rate: { min: "99.9%" },
    attempts: { max: "1000" },
    failures: { max: "0" },
  })[name];

export function blank() {
  return {
    scene: { actors: [] },
    scenarios: { scenarios: [newScenario("load")] },
    invariants: { invariants: [] },
  };
}

function newScenario(name) {
  return { name, duration: "10s", workload: [] };
}

function operations(actor) {
  return [...(actor.routes ?? []), ...(actor.operations ?? [])];
}
function routes(tree, servicesOnly = false) {
  return actors(tree).flatMap((actor) =>
    !actor.name
      ? []
      : (servicesOnly ? (actor.routes ?? []) : operations(actor))
          .map((row) => row.endpoint_name || row.operation_name)
          .filter(Boolean)
          .map((name) => actor.name + "." + name),
  );
}

export function availableProtocols(actor, peer, current) {
  if (!peer) return [];
  const taken = (actor.connections ?? []).filter((c) => c !== current && c.target === peer.name);
  return [
    ...new Set(
      operations(peer)
        .map((r) => r.protocol)
        .filter(Boolean),
    ),
  ].filter((p) => !taken.some((c) => c.protocol === p));
}
function availableTargets(tree, actor, current) {
  const targets = names(actors(tree).filter((peer) => availableProtocols(actor, peer, current).length));
  return targets.sort((a, b) => Number(a === actor.name) - Number(b === actor.name));
}

function availableEntries(tree, scenario, current) {
  const others = (scenario.journeys ?? []).filter((j) => j !== current);
  const taken = new Set(names(others, "entry"));
  return routes(tree, true).filter((entry) => !taken.has(entry));
}

function callTargets(tree, journey) {
  const source = actorFor(tree, journey.entry);
  return (source?.connections ?? []).flatMap((link) => {
    const peer = actorFor(tree, link.target);
    return peer
      ? operations(peer)
          .filter((r) => r.protocol === link.protocol)
          .map((r) => link.target + "." + (r.endpoint_name ?? r.operation_name))
          .filter((id) => id !== journey.entry)
      : [];
  });
}

function unique(rows, base, key = "name") {
  const used = new Set(names(rows, key));
  for (let i = 1; ; i++) {
    const id = i === 1 ? base : base + i;
    if (!used.has(id)) return id;
  }
}

function endpoint(endpoint_name) {
  return { id: crypto.randomUUID(), endpoint_name, protocol: defaultProtocol("routes"), latency_ms: {} };
}

function operation(operation_name) {
  return { id: crypto.randomUUID(), operation_name, protocol: defaultProtocol("operations"), latency_ms: {} };
}

function first(options, hint) {
  if (!options.length) throw Error(hint);
  return options[0];
}

// Percentile labels have four decimal places. Pick an unused rank within the
// largest gap, copying the upper value so a new discrete knot keeps its cost.
function newPoint(points) {
  const ordered = points
    .map((point) => ({
      rank: Math.round(Number(point.percentile?.slice(1)) * 10000),
      value: point.value,
    }))
    .sort((a, b) => a.rank - b.rank);
  if (ordered.at(-1)?.rank !== 1000000) return { percentile: "p100", value: ordered.at(-1)?.value ?? "1" };
  let previous = 0,
    gap = 1,
    next;
  for (const { rank, value } of ordered) {
    if (rank - previous > gap) {
      gap = rank - previous;
      next = { percentile: "p" + (previous + Math.floor(gap / 2)) / 10000, value };
    }
    previous = rank;
  }
  if (!next) throw Error("There are no unused percentile ranks.");
  return next;
}

function newEvent(tree, scenario) {
  const target = first(names(actors(tree)), "Add an actor before scheduling an event.");
  return { target, at: "0ms", duration: scenario.duration, extra_ms: "20" };
}

function newItem(tree, path, variant, rows) {
  const owner = parent(tree, path);
  switch (path.at(-1)) {
    case "actors":
      return variant === "postgres"
        ? {
            id: crypto.randomUUID(),
            name: unique(rows, "db"),
            workers: "8",
            max_connections: "40",
            operations: [operation("read")],
          }
        : {
            id: crypto.randomUUID(),
            name: unique(rows, "api"),
            workers: "8",
            routes: [endpoint("get")],
          };
    case "routes":
      return endpoint(unique(rows, "get", "endpoint_name"));
    case "operations":
      return operation(unique(rows, "read", "operation_name"));
    case "connections": {
      const choices = availableTargets(tree, owner);
      const target = variant || first(choices, "Every actor already has a connection from this service.");
      if (!choices.includes(target)) throw Error("Choose an actor without a connection from this service.");
      return {
        target,
        protocol: availableProtocols(owner, actorFor(tree, target))[0],
        timeout_ms: "100",
        pool: { size: "8" },
      };
    }
    case "scenarios":
      return newScenario(unique(rows, "load"));
    case "workload":
      return {
        id: crypto.randomUUID(),
        journey: first(routes(tree, true), "Add a service with a route before adding traffic."),
        rps: "100",
      };
    case "journeys":
      return {
        entry: first(availableEntries(tree, owner), "Add a service route without a journey first."),
      };
    case "calls":
      return {
        id: crypto.randomUUID(),
        target: first(
          callTargets(tree, owner),
          "Connect the service to an actor with a destination route first.",
        ),
      };
    case "events":
      return newEvent(tree, owner);
    case "points":
      return newPoint(rows);
    case "invariants":
      return {
        name: unique(rows, "objective"),
        target: first(routes(tree), "Add a route or operation first."),
        metric: "latency",
        window: "1s",
        ...fieldsOf("latency"),
      };
    default:
      throw Error("Unknown collection.");
  }
}

export function add(tree, path, variant = "") {
  const owner = parent(tree, path),
    key = path.at(-1);
  const objects = {
    latency_ms: {},
    pool: { size: "8" },
    retry: { max_attempts: "2" },
    queue: { capacity: "16" },
  };
  if (Object.hasOwn(objects, key)) {
    owner[key] ??= objects[key];
    return path;
  }
  const rows = owner[key] ?? [];
  const item = newItem(tree, path, variant, rows);
  if (key === "operations") owner.max_connections ??= "";
  rows.push(item);
  owner[key] = rows;
  return [...path, rows.length - 1];
}

function replace(row, key, from, to) {
  if (row[key] === from) row[key] = to;
}

// Update only the scope of the declaration. An alias in another scenario or a
// step ID in another journey can legitimately have the same spelling.
function rename(tree, path, key, value) {
  const row = at(tree, path),
    old = row[key];
  const siblings = parent(tree, path);
  if (value && siblings.some((other) => other !== row && other[key] === value))
    throw Error("That name is already in use.");
  if (key === "id" && !value) throw Error("A stable ID is required for pairing, replay and prerequisites.");
  if (!old || old === value) return;
  if (key === "alias") {
    const scenario = at(tree, path.slice(0, -2));
    for (const stream of scenario.workload ?? []) replace(stream, "journey", old, value || row.entry);
    return;
  }
  if (key === "id") {
    for (const step of siblings) {
      if (!step.after?.includes(old)) continue;
      step.after = step.after.map((id) => (id === old ? value : id));
    }
    return;
  }
  if (!value) throw Error("Enter a name.");
  const actor = kind(path) === "actors";
  if (!actor && key === "name") return;
  const owner = at(tree, path.slice(0, -2));
  function updateRoute(object, field) {
    const route = object[field];
    if (actor) {
      if (route?.startsWith(old + ".")) object[field] = value + route.slice(old.length);
    } else replace(object, field, owner.name + "." + old, owner.name + "." + value);
  }
  if (actor) {
    for (const source of actors(tree))
      for (const link of source.connections ?? []) replace(link, "target", old, value);
  }
  for (const scenario of scenarios(tree)) {
    if (actor) for (const event of scenario.events ?? []) replace(event, "target", old, value);
    for (const stream of scenario.workload ?? []) updateRoute(stream, "journey");
    for (const journey of scenario.journeys ?? []) {
      updateRoute(journey, "entry");
      for (const step of journey.calls ?? []) updateRoute(step, "target");
    }
  }
  for (const rule of rules(tree)) updateRoute(rule, "target");
}

function setVariant(row, key, mode) {
  if (key === "replicas") {
    const min = (record(row.replicas) ? row.replicas.min : row.replicas) ?? "1";
    if (mode === "range" && !record(row.replicas))
      row.replicas = { min, max: String(Math.min(Number(min) + 1, 100000)) };
    if (mode === "fixed" && record(row.replicas)) row.replicas = min;
    return;
  }
  if (key === "effect") {
    const defaults = {
      extra_ms: "20",
      latency_multiplier: "2",
      unavailable_replicas: "1",
      workers: "1",
    };
    for (const effect of effects) if (effect !== mode) delete row[effect];
    if (effects.includes(mode)) row[mode] ??= defaults[mode];
    return;
  }
  const original = row[key];
  if (mode === "fixed") {
    if (record(original)) {
      const points = original.points ?? [];
      const upper = points.find((p) => Number(p.percentile?.slice(1)) === 100);
      row[key] = upper?.value ?? points.at(-1)?.value ?? "0";
    }
    return;
  }
  const points = record(original)
    ? [...(original.points ?? [])]
    : [{ percentile: "p100", value: original ?? "0" }];
  const rank = (p) => Number(p.percentile?.slice(1));
  row[key] = { points: points.filter((p) => rank(p) !== 0) };
  if (key === "rps") row[key].window = original?.window ?? "1s";
}

export function change(tree, path, key, value) {
  const row = at(tree, path);
  if (key === "$percentile") {
    const rank = value.trim();
    if (!/^p[0-9]+(?:[.][0-9]+)?$/.test(rank) || Object.hasOwn(row, rank))
      throw Error("Enter a new percentile name such as p89.");
    row[rank] = "";
    return;
  }
  if (key.startsWith("$")) return setVariant(row, key.slice(1), value);
  if (key === "metric" && row.metric !== value) {
    const count = (metric) => metric === "attempts" || metric === "failures";
    const max = count(row.metric) && count(value) ? row.max : undefined;
    for (const field of ["min", "max", "percentile"]) delete row[field];
    if (metrics.includes(value)) Object.assign(row, fieldsOf(value));
    if (max !== undefined) row.max = max;
  }
  if (["name", "endpoint_name", "operation_name", "alias", "id"].includes(key))
    rename(tree, path, key, value);
  if (kind(path) === "connections" && key === "target" && value)
    row.protocol = availableProtocols(at(tree, path.slice(0, -2)), actorFor(tree, value), row)[0];
  if (key === "after" && !value.length) value = "";
  if (key === "idle_timeout_ms" && value === "") delete row.idle_eviction;
  if (value === "") delete row[key];
  else row[key] = value;
}

const titles = {
  scene: "Scene",
  actors: "Actors",
  routes: "Routes",
  operations: "Operations",
  connections: "Connections",
  pool: "Connection pool",
  queue: "Worker queue",
  retry: "Retries",
  replicas: "Replica range",
  latency_ms: "Measured response",
  network_ms: "Network delay",
  rps: "Request rate",
  points: "Percentile points",
  scenarios: "Scenarios",
  workload: "Traffic",
  journeys: "Journeys",
  calls: "Calls",
  events: "Events",
  invariants: "Invariants",
};

export function label(tree, path) {
  const row = at(tree, path),
    key = kind(path);
  if (typeof path.at(-1) !== "number") return titles[key] ?? "Model";
  switch (key) {
    case "routes":
      return row.endpoint_name || "Route";
    case "operations":
      return row.operation_name || "Operation";
    case "connections":
      return row.target || "Connection";
    case "journeys":
      return row.alias ? row.alias + " · " + row.entry : row.entry || "Journey";
    case "workload":
      return (row.journey || "Traffic") + " · " + (row.start ?? "0ms");
    case "calls":
      return (row.id ? row.id + " · " : "") + (row.target || "Call");
    case "events":
      return (row.target || "Event") + " · " + (row.at ?? "0ms");
    case "points":
      return (row.percentile || "Point") + " · " + (row.value ?? "—");
    default:
      return row.name || titles[key];
  }
}

const selector = (key, label, options, value) => ({ key: "$" + key, label, type: "switch", options, value });

function choices(tree, group, owner, row, field) {
  switch (group + "." + field.key) {
    case "connections.target":
      return availableTargets(tree, owner, row);
    case "connections.protocol":
      return availableProtocols(owner, actorFor(tree, row.target), row);
    case "workload.journey":
      return [...names(owner.journeys ?? [], "alias"), ...routes(tree, true)];
    case "journeys.entry":
      return availableEntries(tree, owner, row);
    case "calls.target":
      return callTargets(tree, owner);
    case "calls.after": {
      const eligible = (owner.calls ?? []).filter(
        (step) => step !== row && (step.probability_ppm ?? "1000000") === "1000000",
      );
      return [...new Set([...names(eligible, "id"), ...(row.after ?? [])])];
    }
    case "events.target":
      return names(actors(tree));
    case "objective.target":
      return routes(tree);
    default:
      return field.choices;
  }
}
function editor(tree, path, row) {
  const key = kind(path),
    owner = at(tree, path.slice(0, -2));
  if (key === "latency_ms") {
    const fields = Object.keys(row).map((rank) => ({ key: rank, label: rank + " (ms)", type: "decimal" }));
    fields.push({ key: "$percentile", label: "Add percentile", type: "text", placeholder: "p89" });
    return [
      "Full response time, including queueing and downstream calls. Clear a value to remove its percentile.",
      fields,
    ];
  }
  const group = path.length === 1 ? key : ({ scenarios: "scenario", invariants: "objective" }[key] ?? key);
  const subtitle =
    {
      actors: "Capabilities on each replica",
      routes: "HTTP route",
      operations: "PostgreSQL operation",
      connections: "Outbound connection from " + (owner?.name ?? ""),
      pool: "One pool per calling replica, destination and protocol.",
      retry: "The attempt limit includes the original call.",
      calls: "From " + (owner?.entry ?? ""),
      events: "Events on one actor cannot overlap.",
      objective: "Applies to all replicas of the selected route.",
    }[group] ??
    titles[key] ??
    "Model";
  const fields = [];
  if (group === "events") fields.push(selector("effect", "Effect", effects, effectOf(row) ?? ""));
  for (const f of schema[group]) {
    const { key: k, kind, condition, advanced } = f,
      value = row[k];
    if (condition && value === undefined && !(condition in row) && !condition.split("|").includes(row.metric))
      continue;
    const options = choices(tree, group, owner, row, f);
    const field = {
      key: k,
      label: f.label,
      advanced,
      options,
      optional: f.default !== undefined,
      placeholder: f.default,
    };
    if (kind === "range")
      fields.push(selector(k, "Deployment", ["fixed", "range"], record(value) ? "range" : "fixed"));
    if (kind === "rate" || kind === "delay")
      fields.push(
        selector(
          k,
          kind === "rate" ? "Request rate" : "Network delay",
          ["fixed", "discrete"],
          record(value) ? "discrete" : "fixed",
        ),
      );
    if (kind === "list") field.type = "list";
    else if (kind === "strings") field.type = "multi";
    else if (kind === "object" || kind === "percentiles" || record(value)) field.type = "object";
    else if (options) field.type = "choice";
    else if (["integer", "range", "rate"].includes(kind)) field.type = "int";
    else field.type = kind === "decimal" || kind === "delay" ? "decimal" : "text";
    if (k === "id") field.help = "Keep this ID across renames. Changing it creates a new identity.";
    if (k === "acquire_timeout_ms") field.placeholder = parent(tree, path).timeout_ms ?? f.default;
    if (k === "timeout_ms" && group === "connections") field.help = "Includes waiting for a connection.";
    if (k === "percentile" && group === "points") field.placeholder = "p89";
    if (k === "value" && group === "points")
      field.label = path.at(-3) === "rps" ? "Requests per second" : "Time (ms)";
    if (k === "max")
      field.label =
        { latency: "Maximum latency", attempts: "Maximum attempts", failures: "Maximum failures" }[
          row.metric
        ] ?? f.label;
    fields.push(field);
  }
  return [subtitle, fields];
}

export function describe(tree, path) {
  const row = at(tree, path) ?? {};
  const title = label(tree, path);
  if (Array.isArray(row)) return { title, fields: [] };
  const [subtitle, fields] = editor(tree, path, row);
  for (const f of fields) {
    if (typeof row[f.key] === "string") f.value = row[f.key];
  }
  return { title, subtitle, fields };
}
