// The catalog owns only its filters and list position. The host owns playback and the inspector.
const modes = ["Issues", "Services", "Routes", "Checks"];
const size = 40;
const fmt = new Intl.NumberFormat("en-US");
const n = (value) => fmt.format(value);
const count = (value, unit) => n(value) + " " + unit + (value === 1 ? "" : "s");
const option = (id, label) => ({ id, label, note: "", value: "", bad: false });
const title = (s) => s.charAt(0).toUpperCase() + s.slice(1).replaceAll("_", " ");
const names = new Map([
  ["database_connection_utilization", "High connection use"],
  ["database_pools_fit_capacity", "Pools exceed capacity"],
  ["connection_pool_utilization", "Pool utilization"],
  ["worker_utilization", "Worker utilization"],
  ["queue_utilization", "Queue utilization"],
  ["connection_acquisition_fits_timeout", "Pool timeout"],
  ["retry_budget_fits_deadline", "Retry budget"],
  ["latency_below_timeout", "Deadline exceeded"],
]);
const normalize = (s) => String(s).toLowerCase().trim();
const matches = (list, query) => {
  const words = normalize(query).split(/\s+/);
  return words[0] ? list.filter((r) => words.every((w) => r.search.includes(w))) : list;
};

function row(name, note, value, action, { icon = "", tone = "", hint = "", ...meta } = {}) {
  const label = hint || [name, note, value].filter(Boolean).join(" · ");
  return {
    view: { name, note, value, icon, tone, hint: label },
    action,
    search: normalize(
      [
        name,
        note,
        value,
        label,
        action.finding,
        action.route,
        action.service,
        action.kind,
        action.time,
        action.root,
        meta.extra,
      ].join(" "),
    ),
    ...meta,
  };
}

function threshold(rule) {
  const label =
    rule.metric === "success_rate"
      ? "Success ≥ " + rule.min
      : rule.metric === "latency"
        ? "p" + rule.percentile + " ≤ " + rule.max
        : title(rule.metric) + " ≤ " + rule.max;
  return label + " · " + rule.window;
}

function indexContents(contents) {
  const { graph, report, raw } = contents;
  const nodes = new Set(graph.nodes.map((v) => v.id));
  const owners = new Map();
  for (const actor of graph.nodes) for (const route of actor.routes) owners.set(route, actor.id);
  const location = (target) => {
    if (owners.has(target)) return { route: target, service: owners.get(target) };
    if (nodes.has(target)) return { service: target };
    const service = target.replace(/-\d+$/, "");
    return nodes.has(service) ? { service } : {};
  };
  const entry = new Set(graph.workload.map((w) => w.route));
  const first = contents.first?.[0];
  const event =
    first &&
    row(
      first.target,
      first.kind === "connection_limit"
        ? "First refusal"
        : "First failure · " + first.kind.replaceAll("_", " "),
      n(first.tick_ms) + " ms",
      {
        ...location(first.target),
        time: first.tick_ms,
        kind: first.kind,
        ...(first.root != null ? { root: first.root } : {}),
      },
      {
        icon: "first",
        tone: "event",
        hint: [
          first.target,
          first.kind,
          n(first.tick_ms) + " ms",
          first.root != null ? "Request #" + first.root : "",
        ]
          .filter(Boolean)
          .join(" · "),
      },
    );

  const rules = raw?.invariants?.invariants;
  const definitions = new Map((rules || []).map((r) => ["user." + r.name + " " + r.target, r]));
  const gaps = new Map();
  const notices = [];
  for (const text of report.insufficient) {
    const key = text.split(" ", 2).join(" ");
    if (!key.startsWith("user.")) {
      notices.push(text);
      continue;
    }
    if (!gaps.has(key)) gaps.set(key, []);
    gaps.get(key).push(text);
  }
  const perNode = new Map();
  const keys = new Set([...Object.keys(report.violations), ...gaps.keys(), ...definitions.keys()]);
  const checks = [];
  for (const key of keys) {
    const [id, ...parts] = key.split(" ");
    const rule = definitions.get(key);
    const target = rule?.target || parts.join(" ");
    const src = parts.find((p) => owners.has(p)) || parts[0] || "";
    const finding = report.violations[key];
    const missing = gaps.get(key);
    const user = id.startsWith("user.");
    const name = user ? id.slice(5) : names.get(id) || title(id);
    const time = finding?.first_ms;
    const action = { ...location(src), finding: key };
    if (rule) action.rule = rule.name;
    if (finding) {
      if (time == null) action.configuration = true;
      else action.time = time;
      if (action.service) perNode.set(action.service, (perNode.get(action.service) || 0) + 1);
    }
    const status = finding
      ? time == null
        ? "Config"
        : n(time) + " ms"
      : missing
        ? "Insufficient"
        : "Passed";
    const detail = rule ? threshold(rule) : name;
    const note = missing && finding ? detail + " · Missing samples" : detail;
    const hint = [name, target, detail, finding?.evidence, ...(missing || [])].filter(Boolean).join("\n");
    checks.push(
      row(target || name, note, status, action, {
        tone: finding ? "check" : missing ? "missing" : "",
        hint,
        failed: !!finding,
        user,
        missing: !!missing,
        entry: entry.has(src),
        time,
        extra: [rule?.metric, rule?.name].join(" "),
      }),
    );
  }

  const routes = [];
  for (const [route, service] of owners) {
    const metrics = report.routes[route];
    const calls = metrics?.attempts;
    const failures = metrics?.failures;
    const external = entry.has(route);
    const detail = metrics ? count(calls, "attempt") : "No observation";
    routes.push(
      row(
        route,
        (external ? "Entry · " : "") + detail,
        failures
          ? n(failures) + " failed"
          : metrics?.p99_ms == null
            ? "—"
            : "p99 " + n(metrics.p99_ms) + " ms",
        { service, route },
        {
          entry: external,
          failed: failures || 0,
          calls: calls || 0,
          tone: failures ? "error" : "",
          hint: [
            route,
            external ? "Workload entry" : "",
            detail,
            metrics ? n(failures) + " failed" : "",
            metrics?.p99_ms == null ? "No successful p99" : "Successful p99 " + n(metrics.p99_ms) + " ms",
          ]
            .filter(Boolean)
            .join("\n"),
        },
      ),
    );
  }
  const services = graph.nodes.map((actor) => {
    let failed = 0,
      calls = 0;
    for (const name of actor.routes) {
      failed += report.routes[name]?.failures || 0;
      calls += report.routes[name]?.attempts || 0;
    }
    const bad = perNode.get(actor.id) || 0;
    const database = actor.kind === "database";
    const note = count(actor.replicas, "replica") + " · " + count(calls, "attempt");
    const unit = database ? "Database" : "Service";
    return row(
      actor.id,
      note,
      failed ? n(failed) + " failed" : bad ? count(bad, "check") : count(actor.routes.length, "route"),
      { service: actor.id },
      {
        icon: actor.kind,
        tone: failed ? "error" : bad ? "check" : "",
        failed,
        bad,
        calls,
        database,
        hint: [
          unit + " · " + actor.id,
          note,
          count(failed, "failed attempt"),
          count(bad, "violated check"),
        ].join("\n"),
      },
    );
  });
  const alphabetical = (x, y) => x.view.name.localeCompare(y.view.name, "en");
  const impact = (x, y) =>
    y.failed - x.failed || (y.bad || 0) - (x.bad || 0) || y.calls - x.calls || alphabetical(x, y);
  const priority = (x, y) =>
    Number(y.failed) - Number(x.failed) ||
    Number(y.missing) - Number(x.missing) ||
    Number(x.user) - Number(y.user) ||
    Number(y.entry) - Number(x.entry) ||
    (x.time ?? Infinity) - (y.time ?? Infinity) ||
    alphabetical(x, y);
  const orders = [
    { id: "impact", label: "Most failures", compare: impact },
    { id: "calls", label: "Most attempts", compare: (x, y) => y.calls - x.calls || alphabetical(x, y) },
    { id: "name", label: "Name A–Z", compare: alphabetical },
  ];
  const list = (values, filters, sorts) => {
    const choices = filters.map(([id, label, fn]) => ({ id, label, rows: fn ? values.filter(fn) : values }));
    return {
      choices,
      sorts,
      filters: choices.map((c) => option(c.id, c.label + " · " + n(c.rows.length))),
      orders: sorts.map((c) => option(c.id, c.label)),
    };
  };
  const catalogs = {
    Services: list(
      services,
      [
        ["all", "All"],
        ["services", "Services", (r) => !r.database],
        ["database", "Databases", (r) => r.database],
        ["failed", "Failed calls", (r) => r.failed > 0],
      ],
      orders,
    ),
    Routes: list(
      routes,
      [
        ["all", "All"],
        ["entry", "Entry routes", (r) => r.entry],
        ["failed", "Failed calls", (r) => r.failed > 0],
      ],
      orders,
    ),
    Checks: list(
      checks,
      [
        ["all", "All"],
        ["failed", "Violated", (r) => r.failed],
        ["user", "User rules", (r) => r.user],
        ["builtin", "Built-in findings", (r) => !r.user],
        ["missing", "Insufficient", (r) => r.missing],
      ],
      [
        { id: "impact", label: "Failures first", compare: priority },
        { id: "name", label: "Target A–Z", compare: alphabetical },
      ],
    ),
  };
  const issues = [
    ["", "", event ? [event] : [], 1],
    ["Failed checks", "Checks", checks.filter((r) => r.failed).sort(priority), 3, "failed"],
    [
      "Routes with failures",
      "Routes",
      routes.filter((r) => r.failed > 0).sort((a, b) => Number(b.entry) - Number(a.entry) || impact(a, b)),
      5,
      "failed",
    ],
    ["Missing evidence", "Checks", checks.filter((r) => r.missing).sort(priority), 2, "missing"],
  ];
  return { catalogs, issues, notices, rules };
}

export function catalog({ root, render, contents, run, focus, select }) {
  const { catalogs, issues, notices, rules } = indexContents(contents);
  const initial = () => ({ query: "", filter: "all", order: "impact", offset: 0, scroll: 0 });
  const states = new Map(modes.map((name) => [name, initial()]));
  let mode = issues.some(([, , rows]) => rows.length) || notices.length ? "Issues" : "Services";
  let at = states.get(mode);
  let service = typeof focus === "string" ? focus : focus?.service;
  let route = focus?.route;
  let picked,
    visible = [],
    total;
  const el = (sel) => root.querySelector(sel);
  const search = () => el("input[type=search]");
  const button = (i) => el("[data-index='" + i + "']");
  const currentIndex = () => {
    const marked = visible.indexOf(picked);
    if (marked >= 0) return marked;
    if (route && mode !== "Services") return visible.findIndex((r) => r.action.route === route);
    return visible.findIndex((r) => r.action.service === service);
  };
  function highlight() {
    el("[aria-current=true]")?.removeAttribute("aria-current");
    button(currentIndex())?.setAttribute("aria-current", "true");
  }
  function draw(keepInput = false) {
    const grid = catalogs[mode];
    const groups = [];
    const noticesHere = mode === "Issues" || mode === "Checks" ? [...notices] : [];
    let status,
      empty_text = "No matches.",
      end = 0;
    total = 0;
    visible = [];
    const group = (label, tab, count, rows) => {
      groups.push({ label, mode: tab, count, rows: rows.map((r) => ({ ...r.view, active: false })) });
      visible.push(...rows);
    };
    if (!grid) {
      for (const [label, tab, rows, limit, filter] of issues) {
        const hits = matches(rows, at.query);
        if (hits.length)
          group(label, hits.length > limit ? filter + "-" + tab : "", hits.length, hits.slice(0, limit));
      }
      status = "↑ ↓  Browse    ↵  Open    /  Search";
      if (!at.query) empty_text = notices.length ? "No recorded failures." : "No issues reported.";
    } else {
      if (mode === "Checks" && !rules)
        noticesHere.push("Rule definitions unavailable. Showing recorded findings only.");
      const sorted = grid.sorts.find((v) => v.id === at.order);
      const scoped = grid.choices.find((v) => v.id === at.filter);
      const hits = matches(scoped.rows, at.query).slice().sort(sorted.compare);
      total = hits.length;
      end = Math.min(total, at.offset + size);
      if (total) group("", "", total, hits.slice(at.offset, end));
      status = total ? n(at.offset + 1) + "–" + n(end) + " of " + n(total) : "0 matches";
    }
    let index = currentIndex();
    if (index >= 0)
      for (const g of groups) {
        if (index < g.rows.length) {
          g.rows[index].active = true;
          break;
        }
        index -= g.rows.length;
      }
    const html = render(18, {
      tab: mode,
      query: at.query,
      filter: at.filter,
      order: at.order,
      filters: grid?.filters || [],
      orders: grid?.orders || [],
      groups,
      status,
      empty_text,
      notice: noticesHere.join("\n"),
      total,
      offset: at.offset,
      end,
    });
    if (keepInput) {
      const template = document.createElement("template");
      template.innerHTML = html;
      for (const key of [".index-list", ".index-foot"])
        el(key).replaceWith(template.content.querySelector(key));
    } else root.innerHTML = html;
    el(".index-list").scrollTop = at.scroll;
  }
  function switchMode(next, query, filter) {
    at.scroll = el(".index-list").scrollTop;
    mode = next;
    at = states.get(next);
    if (query !== undefined) Object.assign(at, initial(), { query, filter: filter || "all" });
    draw();
  }
  function page(step) {
    const offset = at.offset + size * step;
    if (offset < 0 || offset >= total) return false;
    at.offset = offset;
    at.scroll = 0;
    draw();
    return true;
  }
  function searchRows() {
    at.query = search().value;
    at.offset = at.scroll = 0;
    draw(true);
  }
  function choose(i) {
    picked = visible[i];
    highlight();
    select({ ...picked.action });
  }
  root.onclick = (e) => {
    const target = e.target.closest("button");
    if (!target) return;
    const data = target.dataset;
    if (data.mode) {
      switchMode(data.mode);
      el("[data-mode='" + mode + "']").focus({ preventScroll: true });
    } else if (data.more) {
      const [filter, tab] = data.more.split("-");
      switchMode(tab, at.query, filter);
      search().focus({ preventScroll: true });
    } else if (data.reset !== undefined) {
      switchMode(mode, "");
      search().focus({ preventScroll: true });
    } else if (data.page) {
      page(Number(data.page));
      (el("[data-page='" + data.page + "']:enabled") || el("[data-page]:enabled"))?.focus({
        preventScroll: true,
      });
    } else if (data.index !== undefined) choose(Number(data.index));
  };
  root.oninput = (e) => {
    if (e.target === search()) searchRows();
  };
  root.onchange = (e) => {
    const field = e.target.dataset.field;
    if (!field) return;
    at[field] = e.target.value;
    at.offset = at.scroll = 0;
    draw();
    el("[data-field='" + field + "']").focus({ preventScroll: true });
  };
  root.onkeydown = (e) => {
    if (e.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.target.matches("select")) return;
    const input = e.target === search();
    const i = Number(e.target.dataset.index);
    if (e.key === "Enter" && input && visible.length) {
      e.preventDefault();
      choose(0);
      return;
    }
    if (e.key === "Escape" && at.query) {
      e.preventDefault();
      search().value = "";
      searchRows();
      search().focus();
      return;
    }
    if (!input && e.key === "/") {
      e.preventDefault();
      search().select();
      return;
    }
    if (!input && !Number.isInteger(i)) return;
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    e.stopPropagation();
    const step = e.key === "ArrowDown" ? 1 : -1;
    let next = input ? (step > 0 ? 0 : visible.length - 1) : i + step;
    if (!input && (next < 0 || next >= visible.length)) {
      if (page(step)) next = step > 0 ? 0 : visible.length - 1;
      else {
        if (next < 0) search().focus();
        return;
      }
    }
    button(next)?.focus();
  };
  draw();
  return {
    focus(name, nextRoute) {
      service = name;
      route = nextRoute;
      if (
        picked &&
        (picked.action.service !== name ||
          (nextRoute && picked.action.route && picked.action.route !== nextRoute))
      )
        picked = null;
      highlight();
    },
    show(tab, query) {
      const next = modes.find((v) => normalize(v) === normalize(tab)) || mode;
      switchMode(next, query);
      search().focus({ preventScroll: true });
      search().select();
    },
  };
}
