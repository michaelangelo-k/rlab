// The editor works on the three input documents, never the resolved replay graph.
// Scalar leaves stay strings all the way to the codec, including unsigned 64-bit values.
const at = (tree, path) => path.reduce((row, key) => row?.[key], tree);
const parent = (tree, path) => at(tree, path.slice(0, -1));
const record = (value) => value != null && typeof value === "object" && !Array.isArray(value);
const kind = (path) => (typeof path.at(-1) === "number" ? path.at(-2) : path.at(-1));
const actors = (tree) => tree.scene.actors ?? [];
const scenarios = (tree) => tree.scenarios.scenarios ?? [];
const rules = (tree) => tree.invariants.invariants ?? [];
const protocol = (actor) => (actor.type === "postgres" ? "postgres_simple" : "http1");
const actorFor = (tree, route) => actors(tree).find((a) => a.name === route?.split(".")[0]);
const names = (rows, key = "name") => rows.map((row) => row[key]).filter(Boolean);
const effects = ["extra_ms", "latency_multiplier", "unavailable_replicas", "workers"];
const metrics = ["latency", "success_rate", "attempts", "failures"];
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

function routes(tree, servicesOnly = false) {
  return actors(tree).flatMap((actor) => {
    if (!actor.name || (servicesOnly && actor.type !== "service")) return [];
    const local =
      actor.type === "service"
        ? names(actor.routes ?? [], "endpoint_name")
        : names(actor.operations ?? [], "operation_name");
    return local.map((id) => actor.name + "." + id);
  });
}

function availableTargets(tree, actor, current) {
  const others = (actor.connections ?? []).filter((c) => c !== current);
  const taken = new Set(names(others, "target"));
  const targets = names(actors(tree)).filter((id) => !taken.has(id));
  // A service can call another route on itself. Prefer a peer by default.
  return targets.sort((a, b) => Number(a === actor.name) - Number(b === actor.name));
}

function availableEntries(tree, scenario, current) {
  const others = (scenario.journeys ?? []).filter((j) => j !== current);
  const taken = new Set(names(others, "entry"));
  return routes(tree, true).filter((entry) => !taken.has(entry));
}

function callTargets(tree, journey) {
  const source = actorFor(tree, journey.entry);
  const connected = new Set(names(source?.connections ?? [], "target"));
  return routes(tree).filter((id) => connected.has(id.split(".")[0]) && id !== journey.entry);
}

function unique(rows, base, key = "name") {
  const used = new Set(names(rows, key));
  for (let i = 1; ; i++) {
    const id = i === 1 ? base : base + i;
    if (!used.has(id)) return id;
  }
}

function endpoint(endpoint_name) {
  return { endpoint_name, protocol: "http1", local_work_ms: "2" };
}

function operation(operation_name) {
  return { operation_name, protocol: "postgres_simple", local_work_ms: "5" };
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

function milliseconds(text) {
  const match = /^(\d+)(ms|s|m)$/.exec(text);
  return match ? Number(match[1]) * { ms: 1, s: 1000, m: 60000 }[match[2]] : 0;
}

function newEvent(tree, scenario) {
  const duration = milliseconds(scenario.duration);
  if (!actors(tree).length) throw Error("Add an actor before scheduling an event.");
  for (const target of names(actors(tree))) {
    const busy = (scenario.events ?? [])
      .filter((e) => e.target === target)
      .sort((a, b) => milliseconds(a.at) - milliseconds(b.at));
    let time = 0;
    for (const event of [...busy, { at: scenario.duration }]) {
      const room = milliseconds(event.at) - time;
      if (room > 0 && time < duration)
        return { target, at: time + "ms", duration: Math.min(room, 1000) + "ms", extra_ms: "20" };
      time = Math.max(time, milliseconds(event.at) + milliseconds(event.duration));
    }
  }
  throw Error("Make room in the scenario for another event.");
}

function newItem(tree, path, variant, rows) {
  const owner = parent(tree, path);
  switch (path.at(-1)) {
    case "actors":
      return variant === "postgres"
        ? {
            type: "postgres",
            name: unique(rows, "db"),
            workers: "8",
            max_connections: "40",
            operations: [operation("read")],
          }
        : { type: "service", name: unique(rows, "api"), workers: "8", routes: [endpoint("get")] };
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
        protocol: protocol(actorFor(tree, target)),
        timeout_ms: "100",
        pool: { size: "8" },
      };
    }
    case "scenarios":
      return newScenario(unique(rows, "load"));
    case "workload":
      return {
        journey: first(routes(tree, true), "Add a service with a route before adding traffic."),
        rps: "100",
      };
    case "journeys":
      return {
        entry: first(availableEntries(tree, owner), "Add a service route without a journey first."),
      };
    case "calls":
      return {
        target: first(
          callTargets(tree, owner),
          "Connect the service to an actor with a destination route first.",
        ),
      };
    case "events":
      return newEvent(tree, owner);
    case "points":
      return path.at(-2) === "latency_ms" ? { percentile: "", value: "" } : newPoint(rows);
    case "histogram":
      return { value: "", count: "" };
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
  const objects = { pool: { size: "8" }, retry: { max_attempts: "2" }, queue: { capacity: "16" } };
  if (Object.hasOwn(objects, key)) {
    owner[key] ??= objects[key];
    return path;
  }
  const rows = owner[key] ?? [];
  const item = newItem(tree, path, variant, rows);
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
  if (!old || old === value) return;
  if (key === "alias") {
    const scenario = at(tree, path.slice(0, -2));
    for (const stream of scenario.workload ?? []) replace(stream, "journey", old, value || row.entry);
    return;
  }
  if (key === "id") {
    for (const step of siblings) {
      if (!step.after?.includes(old)) continue;
      if (!value) throw Error("Remove this step from prerequisites before clearing its ID.");
      step.after = step.after.map((id) => (id === old ? value : id));
    }
    return;
  }
  if (!value) throw Error("Enter a name.");
  if (kind(path) === "scenarios" && tree.scenarios.calibration)
    replace(tree.scenarios.calibration, "baseline", old, value);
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
  // A measured response includes dependencies. Never reinterpret it as
  // worker time, or turn a synthetic duration into observational evidence.
  if (key === "timing") {
    const measured = mode === "measured_response";
    delete row[measured ? "local_work_ms" : "latency_ms"];
    row[measured ? "latency_ms" : "local_work_ms"] ??= "";
    return;
  }
  if (key === "latency_ms") {
    const { boundary } = row.latency_ms ?? {};
    if (mode === "fixed") row.latency_ms = "";
    else {
      row.latency_ms = mode === "histogram" ? { histogram: [] } : { points: [] };
      if (boundary) row.latency_ms.boundary = boundary;
    }
    return;
  }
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
  if (mode === "linear") {
    if (!points.some((p) => rank(p) === 0)) {
      const min = points.reduce((a, b) => (!a || rank(b) < rank(a) ? b : a), null);
      points.unshift({ percentile: "p0", value: min?.value ?? "0" });
    }
    row[key] = { points, interpolation: "linear" };
  } else {
    row[key] = { points: points.filter((p) => rank(p) !== 0) };
    if (key === "rps") row[key].window = original?.window ?? "1s";
  }
}

export function change(tree, path, key, value) {
  const row = at(tree, path);
  if (["$baseline", "$seeds", "$lead_percent", "$correlation"].includes(key)) {
    const field = key.slice(1);
    const calibration = (tree.scenarios.calibration ??= {});
    if (value) calibration[field] = field === "baseline" ? value : value.split(",").map((v) => v.trim());
    else delete calibration[field];
    if (!Object.keys(calibration).length) delete tree.scenarios.calibration;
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
    row.protocol = protocol(actorFor(tree, value));
  if (key === "after" && !value.length) value = "";
  if (key === "idle_timeout_ms" && value === "") delete row.idle_eviction;
  if (value === "" && key !== "latency_ms" && key !== "local_work_ms") delete row[key];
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
  local_work_ms: "Local work",
  latency_ms: "Measured response",
  histogram: "Histogram",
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
    case "histogram":
      return (row.value || "—") + " ms";
    default:
      return row.name || titles[key];
  }
}

const field = (key, label, type, extra) => ({ key, label, type, ...extra });
const text = (key, label, extra) => field(key, label, "text", extra);
const int = (key, label, extra) => field(key, label, "int", extra);
const choice = (key, label, options, extra) => field(key, label, "choice", { options, ...extra });
const list = (key, label, extra) => field(key, label, "list", extra);
const object = (key, extra) => field(key, titles[key], "object", extra);
const optional = (placeholder, help) => ({ optional: true, placeholder, help });
const advanced = (placeholder, help) => ({ ...optional(placeholder, help), advanced: true });
const discipline = () => choice("discipline", "Waiting order", ["fifo", "lifo"], optional("fifo"));
const selector = (key, label, options, value) => field("$" + key, label, "switch", { options, value });

function profile(row, key, title, extra) {
  const varying = record(row[key]);
  const modes = key === "local_work_ms" ? ["fixed", "discrete", "linear"] : ["fixed", "discrete"];
  const mode = varying ? (row[key].interpolation ?? "discrete") : "fixed";
  return [
    selector(key, key === "local_work_ms" ? "Distribution" : title, modes, mode),
    varying ? object(key) : int(key, key === "rps" ? "Requests per second" : title + " (ms)", extra),
  ];
}

function timingFields(row) {
  const measured = "latency_ms" in row;
  const local = "local_work_ms" in row;
  const mode = measured === local ? "" : measured ? "measured_response" : "local_work";
  const timing = selector("timing", "Timing input", ["local_work", "measured_response"], mode);
  if (!mode) return [{ ...timing, help: "Choose one timing input for this operation." }];
  if (local) {
    timing.help = "Starts when a worker takes the request. Independent calls can run at the same time.";
    return [timing, ...profile(row, "local_work_ms", "Local work")];
  }
  const latency = row.latency_ms;
  const format = !record(latency) ? "fixed" : latency.histogram ? "histogram" : "percentiles";
  timing.help =
    "Includes downstream waits. Set a deadline or timeout on each caller so RLab can fit local work.";
  return [
    timing,
    selector("latency_ms", "Observations", ["fixed", "percentiles", "histogram"], format),
    format === "fixed" ? int("latency_ms", "Server time (ms)") : object("latency_ms"),
  ];
}

function calibrationFields(tree) {
  const settings = tree.scenarios.calibration;
  if (!settings && !actors(tree).some((a) => (a.routes ?? a.operations ?? []).some((r) => "latency_ms" in r)))
    return [];
  const models = scenarios(tree);
  const baseline = choice(
    "$baseline",
    "Calibration baseline",
    names(models.filter((s) => !s.events?.length)),
    {
      ...(models.length === 1 ? optional("This scenario") : {}),
      value: settings?.baseline,
      help:
        models.length === 1
          ? "RLab fits measured responses with events removed."
          : "Choose the event-free scenario that produced the measurements. This applies to every scenario.",
    },
  );
  const series = (field, title, hint, help) =>
    text("$" + field, title, {
      ...advanced(hint, help),
      value: settings?.[field]?.join(", "),
    });
  return [
    baseline,
    series(
      "seeds",
      "Calibration seeds",
      "Scenario seed",
      "Separate values with commas. RLab tests up to 64 combinations.",
    ),
    series(
      "lead_percent",
      "Lead time (%)",
      "Automatic",
      "Share of spare time before the first call, from 0 to 100.",
    ),
    series(
      "correlation",
      "Correlation",
      "Automatic",
      "Choose independent, aligned or staggered. Separate values with commas.",
    ),
  ];
}

function editor(tree, path, row) {
  const key = kind(path),
    owner = at(tree, path.slice(0, -2));
  if (path.length === 1) {
    const collection = key === "scene" ? "actors" : key;
    return [titles[key], [list(collection, titles[collection])]];
  }
  switch (key) {
    case "actors": {
      const postgres = row.type === "postgres",
        range = record(row.replicas);
      return [
        postgres ? "PostgreSQL" : "Service",
        [
          text("name", "Name"),
          int("workers", "Workers per replica"),
          selector("replicas", "Deployment", ["fixed", "range"], range ? "range" : "fixed"),
          range ? object("replicas") : int("replicas", "Replicas", optional("1")),
          ...(postgres
            ? [int("max_connections", "Sessions per replica"), list("operations", "Operations")]
            : [list("routes", "HTTP routes"), list("connections", "Connections", optional("None"))]),
          object("queue", optional("Reject when busy")),
        ],
      ];
    }
    case "replicas":
      return [
        "Choose a fixed count in this range for each run.",
        [int("min", "Minimum replicas"), int("max", "Maximum replicas")],
      ];
    case "queue":
      return [
        "Requests waiting for a worker on each replica.",
        [int("capacity", "Waiting places"), discipline()],
      ];
    case "routes":
    case "operations": {
      const http = key === "routes";
      return [
        http ? "HTTP route" : "PostgreSQL operation",
        [
          http ? text("endpoint_name", "Route name") : text("operation_name", "Operation name"),
          choice("protocol", "Protocol", [http ? "http1" : "postgres_simple"]),
          ...timingFields(row),
          ...(http
            ? [choice("response_class", "Response class", ["2xx", "3xx", "4xx", "5xx"], optional("2xx"))]
            : []),
          choice("on_disconnect", "On disconnect", ["cancel", "continue"], advanced("cancel")),
        ],
      ];
    }
    case "connections": {
      const target = actorFor(tree, row.target);
      return [
        "Outbound connection from " + owner.name,
        [
          choice("target", "Destination", availableTargets(tree, owner, row)),
          choice("protocol", "Protocol", target ? [protocol(target)] : ["http1", "postgres_simple"]),
          int("timeout_ms", "Attempt timeout (ms)", { help: "Includes waiting for a connection." }),
          object("pool"),
          object("retry", optional("One attempt")),
          choice(
            "balance",
            "Load balancing",
            ["round_robin", "random", "least_loaded"],
            optional("round_robin"),
          ),
          ...profile(row, "network_ms", "Network delay", optional("0")),
          int("dns_ttl_ms", "DNS cache (ms)", advanced("Live endpoints")),
          choice("propagate_deadline", "Forward deadline", ["true", "false"], advanced("false")),
          int("cancel_ms", "Cancellation delay (ms)", advanced("0")),
        ],
      ];
    }
    case "pool":
      return [
        "One pool per calling replica for this destination.",
        [
          int("size", "Maximum sessions"),
          int("min_size", "Minimum sessions", optional("0")),
          int("queue_capacity", "Waiting places", optional("0")),
          discipline(),
          int(
            "acquire_timeout_ms",
            "Acquisition timeout (ms)",
            optional(parent(tree, path).timeout_ms ?? "Attempt timeout"),
          ),
          choice("reuse", "Reuse order", ["lifo", "fifo"], advanced("lifo")),
          int("idle_timeout_ms", "Idle timeout (ms)", advanced("Unlimited")),
          ...("idle_timeout_ms" in row || "idle_eviction" in row
            ? [choice("idle_eviction", "Evict idle sessions", ["excess", "all"], advanced("excess"))]
            : []),
          int("max_lifetime_ms", "Maximum lifetime (ms)", advanced("Unlimited")),
        ],
      ];
    case "retry":
      return [
        "The attempt limit includes the original call.",
        [
          int("max_attempts", "Maximum attempts", optional("1")),
          choice("backoff", "Backoff", ["fixed", "linear", "exponential"], optional("fixed")),
          int("initial_delay_ms", "Initial delay (ms)", optional("0")),
          int("max_delay_ms", "Maximum delay (ms)", optional("60000")),
          choice("jitter", "Jitter", ["none", "full"], optional("none")),
        ],
      ];
    case "latency_ms": {
      const histogram = "histogram" in row;
      const timer = choice(
        "boundary",
        "Timer starts at",
        ["server", "handler", "client"],
        optional("server"),
      );
      const starts = {
        server: "From arrival at the server, including its queue.",
        handler: "From worker admission, excluding the server queue.",
        client: "From the caller’s attempt, including the pool and network.",
      };
      timer.help = Object.hasOwn(starts, row.boundary ?? "server")
        ? starts[row.boundary ?? "server"]
        : "Choose a timer boundary.";
      if (histogram)
        return [
          "Use the count at each distinct duration. Subtract earlier counts from cumulative totals first.",
          [timer, list("histogram", "Histogram bins")],
        ];
      const named = Object.keys(row).filter((k) => /^p\d/.test(k));
      return [
        named.length
          ? "Edit measured times here. Use Source to add or rename percentile keys."
          : "Enter measured percentiles. The caller timeout bounds the curve when p100 is absent.",
        [
          timer,
          choice("interpolation", "Curve", ["exponential", "power", "linear", "step"], optional("Automatic")),
          ...(named.length ? named.map((k) => int(k, k + " (ms)")) : [list("points", "Percentile points")]),
        ],
      ];
    }
    case "histogram":
      return [
        "Count responses that took exactly this long.",
        [int("value", "Time (ms)"), int("count", "Responses")],
      ];
    case "local_work_ms":
    case "network_ms":
    case "rps":
      return [
        row.interpolation === "linear"
          ? "Include p0 and p100. Values increase or stay level."
          : "Include p100. Values increase or stay level.",
        [
          ...(key === "rps" ? [text("window", "Sampling window", { placeholder: "1s" })] : []),
          list("points", "Percentile points"),
        ],
      ];
    case "points":
      return [
        "Use up to four decimal places for the percentile.",
        [
          text("percentile", "Percentile", { placeholder: "p99" }),
          int("value", path.at(-3) === "rps" ? "Requests per second" : "Time (ms)"),
        ],
      ];
    case "scenarios":
      return [
        "Scenario",
        [
          text("name", "Name"),
          text("duration", "Duration", { placeholder: "10s" }),
          list("workload", "Traffic streams"),
          list("journeys", "Journeys", optional("None")),
          list("events", "Events", optional("None")),
          int("seed", "Random seed", advanced("0")),
          ...calibrationFields(tree),
        ],
      ];
    case "workload": {
      const entry = owner.journeys?.find((j) => j.alias && j.alias === row.journey)?.entry ?? row.journey;
      const route = actorFor(tree, entry)?.routes?.find((r) => r.endpoint_name === entry?.split(".")[1]);
      return [
        "Incoming traffic",
        [
          choice("journey", "Route or alias", [
            ...names(owner.journeys ?? [], "alias"),
            ...routes(tree, true),
          ]),
          ...profile(row, "rps", "Request rate"),
          text("start", "Start", optional("0ms")),
          text("duration", "Duration", optional("Until scenario ends")),
          int(
            "deadline_ms",
            "Caller deadline (ms)",
            route && "latency_ms" in route
              ? { help: "Measured responses need the caller’s deadline." }
              : optional("No deadline"),
          ),
        ],
      ];
    }
    case "journeys":
      return [
        "Calls issued by one service route.",
        [
          choice("entry", "Entry route", availableEntries(tree, owner, row)),
          text("alias", "Alias", optional("Use the route name")),
          list("calls", "Downstream calls", optional("None")),
        ],
      ];
    case "calls": {
      const eligible = (owner.calls ?? []).filter(
        (step) => step !== row && (step.probability_ppm ?? "1000000") === "1000000",
      );
      return [
        "From " + owner.entry,
        [
          choice("target", "Call destination", callTargets(tree, owner)),
          int("count", "Copies per request", optional("1")),
          text("id", "Step ID", optional("Unnamed", "Name a step so other calls can wait for it.")),
          field("after", "Wait for success", "multi", {
            options: [...new Set([...names(eligible, "id"), ...(row.after ?? [])])],
            ...optional("No prerequisites", "Only named, unconditional steps can be prerequisites."),
          }),
          int(
            "probability_ppm",
            "Probability (ppm)",
            optional("1000000", "1,000,000 means every copy runs."),
          ),
        ],
      ];
    }
    case "events": {
      const effect = effectOf(row);
      const captions = {
        extra_ms: "Additional latency (ms)",
        workers: "Workers per replica",
        unavailable_replicas: "Unavailable replicas",
        latency_multiplier: "Latency multiplier",
      };
      return [
        "Events on one actor cannot overlap.",
        [
          choice("target", "Actor", names(actors(tree))),
          text("at", "Start", { placeholder: "0ms" }),
          text("duration", "Duration", { placeholder: "1s" }),
          selector("effect", "Effect", effects, effect ?? ""),
          ...effects.filter((e) => e in row).map((e) => int(e, captions[e])),
        ],
      ];
    }
    case "invariants": {
      const threshold = {
        latency: [
          int("percentile", "Successful latency percentile", { help: "Whole number from 1 to 100." }),
          text("max", "Maximum latency", { placeholder: "250ms" }),
        ],
        success_rate: [text("min", "Minimum success rate", { placeholder: "99.9%" })],
        attempts: [int("max", "Maximum attempts")],
        failures: [int("max", "Maximum failures")],
      };
      return [
        "Applies to all replicas of the selected route.",
        [
          text("name", "Name"),
          choice("target", "Route or operation", routes(tree)),
          choice("metric", "Metric", metrics),
          ...(metrics.includes(row.metric) ? threshold[row.metric] : []),
          text("window", "Observation window", { placeholder: "1s" }),
          int("min_samples", "Minimum samples", optional("1")),
        ],
      ];
    }
    default:
      throw Error("Unknown model section.");
  }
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
