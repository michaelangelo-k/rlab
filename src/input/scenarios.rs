use super::timing::Values;
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    scenarios: Vec<Definition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    name: String,
    duration: String,
    workload: Vec<Source>,
    #[serde(default)]
    journeys: Vec<Journey>,
    #[serde(default)]
    events: Vec<Change>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Journey {
    entry: String,
    alias: Option<String>,
    #[serde(default)]
    calls: Vec<Options>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    target: String,
    id: String,
    after: Option<Vec<String>>,
    count: Option<usize>,
    probability_ppm: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    id: String,
    journey: String,
    rps: Rate,
    #[serde(
        rename = "timeout_ms",
        deserialize_with = "timing::optional_millis",
        default
    )]
    timeout_ps: Option<u64>,
    start: Option<String>,
    duration: Option<String>,
}

type Rate = timing::ScalarOr<WindowedRate>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WindowedRate {
    window: String,
    points: Vec<timing::Point>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    target: String,
    at: String,
    duration: String,
    unavailable_replicas: Option<usize>,
    latency_multiplier: Option<u64>,
    #[serde(
        rename = "extra_ms",
        deserialize_with = "timing::optional_millis",
        default
    )]
    extra_ps: Option<u64>,
    workers: Option<usize>,
}

fn stop(start: u64, duration: Option<&str>, length: u64) -> Result<u64, String> {
    let end = match duration {
        None => length,
        Some(value) => start
            .checked_add(duration_ps(value)?)
            .ok_or("time interval overflow")?,
    };
    if end <= start || end > length {
        return Err("time interval must be nonempty and inside the scenario".into());
    }
    Ok(end)
}

impl Source {
    fn resolve(self, entry: usize, length: u64) -> Result<Stream, String> {
        let start_ps = duration_ps(self.start.as_deref().unwrap_or("0ms"))?;
        let end_ps = stop(start_ps, self.duration.as_deref(), length)?;
        if let Some(deadline) = self.timeout_ps {
            timing::check_duration("timeout_ms", deadline, 1, DAY)?;
        }
        const FIXED_WINDOW_PS: u64 = SECOND;
        let (values, window_ps) = match self.rps {
            Rate::Fixed(n) => (Values::Fixed(n), FIXED_WINDOW_PS),
            Rate::Varying(WindowedRate { window, points }) => (
                Values::Varying(timing::Percentiles { points }),
                timing::check_duration("rps.window", duration_ps(&window)?, 1, DAY)?,
            ),
        };
        let rps = values
            .compile(|n| in_range("distribution maximum", n, 0, MILLION))
            .map_err(|e| format!("rps: {e}"))?;
        if rps.max() == 0 {
            return Err("peak rps must be positive".into());
        }
        Ok(Stream {
            key: id_key(&["workload", &self.id]),
            id: self.id,
            entry,
            window_ps: if rps.is_fixed() {
                FIXED_WINDOW_PS
            } else {
                window_ps
            },
            rps,
            timeout_ps: self.timeout_ps,
            start_ps,
            end_ps,
        })
    }
}

impl Change {
    fn resolve(self, actors: &[Actor], length: u64) -> Result<Event, String> {
        let actor = actors
            .iter()
            .position(|a| a.name == self.target)
            .ok_or_else(|| format!("unknown event target {}", self.target))?;
        let start_ps = duration_ps(&self.at)?;
        let end_ps = stop(start_ps, Some(&self.duration), length)?;
        let effect = match (
            self.unavailable_replicas,
            self.latency_multiplier,
            self.extra_ps,
            self.workers,
        ) {
            (Some(n), None, None, None) => Effect::UnavailableReplicas(in_range(
                "unavailable_replicas",
                n,
                1,
                actors[actor].replicas,
            )?),
            (None, Some(n), None, None) => {
                Effect::LatencyMultiplier(in_range("latency_multiplier", n, 1, 1000)?)
            }
            (None, None, Some(n), None) => {
                Effect::ExtraPs(timing::check_duration("extra_ms", n, 1, DAY)?)
            }
            (None, None, None, Some(n)) => {
                Effect::Workers(in_range("workers", n, 1, actors[actor].workers)?)
            }
            _ => return Err(format!("event on {} needs exactly one effect", self.target)),
        };
        Ok(Event {
            actor,
            start_ps,
            end_ps,
            effect,
        })
    }
}

// Resolve local step names once. Keep the route graph separate: two steps
// may call the same route and still depend on different results.
fn gates_for(
    names: BTreeMap<String, usize>,
    after: Vec<Option<Vec<String>>>,
    calls: &[Call],
    links: &[Connection],
) -> Result<Vec<Gate>, String> {
    if after.iter().all(Option::is_none) {
        return Ok(vec![]);
    }
    let mut gates = vec![Gate::default(); calls.len()];
    for (i, parents) in after.into_iter().enumerate() {
        let Some(parents) = parents else { continue };
        in_range("after length", parents.len(), 1, calls.len())?;
        let mut seen = BTreeSet::new();
        for name in parents {
            let &j = names
                .get(&name)
                .ok_or_else(|| format!("unknown prerequisite {name}"))?;
            if !seen.insert(j) {
                return Err(format!("duplicate prerequisite {name}"));
            }
            if calls[j].probability_ppm != MILLION {
                return Err(format!("prerequisite {name} must run unconditionally"));
            }
            gates[j].unlocks.push(i);
            gates[i].prerequisites += 1;
        }
    }
    let mut left: Vec<_> = gates.iter().map(|g| g.prerequisites).collect();
    let mut ready: Vec<_> = (0..gates.len()).filter(|&i| left[i] == 0).collect();
    let mut visited = 0;
    while let Some(i) = ready.pop() {
        visited += 1;
        let call = calls[i];
        let span = gates[i]
            .budget_before_ps
            .checked_add(links[call.connection].attempt_budget_ps())
            .ok_or("prerequisite time overflow")?;
        for k in 0..gates[i].unlocks.len() {
            let j = gates[i].unlocks[k];
            gates[j].budget_before_ps = gates[j].budget_before_ps.max(span);
            left[j] -= 1;
            if left[j] == 0 {
                ready.push(j);
            }
        }
    }
    if visited != calls.len() {
        return Err("cycle in call prerequisites".into());
    }
    Ok(gates)
}

impl Definition {
    fn resolve(self, name: String, actors: &[Actor], routes: &[Route]) -> Result<Scenario, String> {
        let duration_ps = timing::check_duration("duration", duration_ps(&self.duration)?, 1, DAY)?;
        let table: BTreeMap<_, _> = routes
            .iter()
            .enumerate()
            .map(|(i, r)| (r.name.as_str(), i))
            .collect();
        let route = |s: &str| {
            table
                .get(s)
                .copied()
                .ok_or_else(|| format!("unknown route {s}"))
        };
        let entry = |s: &str| {
            let id = route(s)?;
            if routes[id].protocol() != Protocol::Http1 {
                return Err(format!("entry {s} must be a service route"));
            }
            Ok(id)
        };

        // One call list per route, independent of which path reached it.
        let mut entries = BTreeMap::new();
        let mut calls = vec![vec![]; routes.len()];
        let mut call_ids = vec![vec![]; routes.len()];
        let mut gates = vec![vec![]; routes.len()];
        let mut defined = vec![None; routes.len()];
        for (j, journey) in self.journeys.into_iter().enumerate() {
            let source = entry(&journey.entry)?;
            let origin = &routes[source];
            if let Some(first) = defined[source].replace(j) {
                return Err(format!(
                    "multiple journeys define {} at journeys[{first}] and journeys[{j}]",
                    origin.name
                ));
            }
            entries.insert(journey.entry, source);
            if let Some(alias) = journey.alias {
                name_ok(&alias)?;
                if let Some(previous) = entries.insert(alias.clone(), source) {
                    let first = defined[previous].unwrap();
                    return Err(format!(
                        "duplicate alias {alias} at journeys[{first}] and journeys[{j}]"
                    ));
                }
            }
            let links = &actors[origin.actor].connections;
            let mut names = BTreeMap::new();
            let mut after = Vec::new();
            in_range("call declarations", journey.calls.len(), 0, 10_000)?;
            let steps = indexed(journey.calls, "calls", "call id", |v| &v.id)
                .map_err(|e| format!("{}: {e}", origin.name))?;
            for (step, (id, (_, v))) in steps.into_iter().enumerate() {
                names.insert(id, step);
                after.push(v.after);
                let to = v.target;
                let target = route(&to)?;
                let connection = links
                    .iter()
                    .position(|link| {
                        link.target == routes[target].actor
                            && link.protocol == routes[target].protocol()
                    })
                    .ok_or_else(|| format!("{} requires a connection for {to}", origin.name))?;
                calls[source].push(Call {
                    key: id_key(&["call", &origin.id, &v.id]),
                    target,
                    connection,
                    count: in_range("count", v.count.unwrap_or(1), 1, 10_000)?,
                    probability_ppm: in_range(
                        "probability_ppm",
                        v.probability_ppm.unwrap_or(MILLION),
                        0,
                        MILLION,
                    )?,
                });
                call_ids[source].push(v.id);
            }
            gates[source] = gates_for(names, after, &calls[source], links)
                .map_err(|e| format!("{}: {e}", origin.name))?;
        }
        in_range("workload streams", self.workload.len(), 1, 4096)?;
        let mut rate_windows = 0;
        let mut workload = Vec::new();
        for (_, stream) in
            indexed(self.workload, "workload", "workload id", |w| &w.id)?.into_values()
        {
            let id = match entries.get(&stream.journey) {
                Some(&i) => i,
                None => entry(&stream.journey)?,
            };
            entries.insert(routes[id].name.clone(), id);
            let stream = stream.resolve(id, duration_ps)?;
            if !stream.rps.is_fixed() {
                rate_windows += (stream.end_ps - stream.start_ps).div_ceil(stream.window_ps);
                if rate_windows > 10_000_000 {
                    return Err("too many rate windows across workload streams".into());
                }
            }
            workload.push(stream);
        }
        let reachable = check_graph(&calls, routes, &workload)?;
        in_range("events", self.events.len(), 0, 4096)?;
        let mut events = self
            .events
            .into_iter()
            .map(|e| e.resolve(actors, duration_ps))
            .collect::<Result<Vec<_>, _>>()?;
        events.sort_by_key(|e| (e.actor, e.start_ps));
        for w in events.windows(2) {
            if w[0].actor == w[1].actor && w[0].end_ps > w[1].start_ps {
                return Err(format!("overlapping events on {}", actors[w[0].actor].name));
            }
        }
        // Compile contiguous declarations of the same effect as one interval.
        // A boundary inside an interval must not wake blocked workers.
        events.retain(|e| e.effect != Effect::LatencyMultiplier(1));
        events.dedup_by(|next, prior| {
            if prior.actor == next.actor
                && prior.end_ps == next.start_ps
                && prior.effect == next.effect
            {
                prior.end_ps = next.end_ps;
                true
            } else {
                false
            }
        });
        events.sort_by_key(|e| e.start_ps);
        // Merge equivalent intervals before considering the local capacity.
        // Comparison must see the same worker limit on either deployment.
        let (events, skipped_worker_limits) = events
            .into_iter()
            .partition(|e| e.effect != Effect::Workers(actors[e.actor].workers));
        let mut scenario = Scenario {
            pattern: Default::default(),
            burst_gap_ps: None,
            compare: false,
            name,
            duration_ps,
            seed: 0,
            timing: None,
            workload,
            entries,
            declarations: BTreeMap::new(),
            calls,
            call_ids,
            gates,
            events,
            skipped_worker_limits,
        };
        scenario.retain_executable(&reachable);
        Ok(scenario)
    }
}

impl Scenario {
    // Every reference, gate, fanout and cycle was checked on the full
    // declaration graph. A disabled step cannot be a prerequisite, so
    // removing it leaves every retained step's budget and indegree intact.
    fn retain_executable(&mut self, reachable: &[bool]) {
        for (i, &active) in reachable.iter().enumerate() {
            let steps = &mut self.calls[i];
            if steps.is_empty() || (active && steps.iter().all(|c| c.probability_ppm > 0)) {
                continue;
            }
            let original = DeclaredSteps {
                calls: std::mem::take(steps),
                ids: std::mem::take(&mut self.call_ids[i]),
                gates: std::mem::take(&mut self.gates[i]),
            };
            if active {
                let mut slots = vec![None; original.calls.len()];
                for (j, &call) in original.calls.iter().enumerate() {
                    if call.probability_ppm > 0 {
                        slots[j] = Some(steps.len());
                        steps.push(call);
                        self.call_ids[i].push(original.ids[j].clone());
                    }
                }
                if original
                    .gates
                    .iter()
                    .enumerate()
                    .any(|(j, gate)| slots[j].is_some() && gate.prerequisites > 0)
                {
                    for (j, gate) in original.gates.iter().enumerate() {
                        if slots[j].is_some() {
                            self.gates[i].push(Gate {
                                prerequisites: gate.prerequisites,
                                unlocks: gate.unlocks.iter().filter_map(|&k| slots[k]).collect(),
                                budget_before_ps: gate.budget_before_ps,
                            });
                        }
                    }
                }
            }
            self.declarations.insert(i, original);
        }
    }
}

// Kahn's algorithm computes the longest dependency chain without recursive
// parsing of user-supplied graphs. Repeated calls still represent one level.
fn check_graph(
    calls: &[Vec<Call>],
    routes: &[Route],
    workload: &[Stream],
) -> Result<Vec<bool>, String> {
    let mut reachable = vec![false; routes.len()];
    for stream in workload {
        reachable[stream.entry] = true;
    }
    let mut incoming = vec![0usize; routes.len()];
    for edges in calls {
        let mut fanout = 0;
        for call in edges {
            incoming[call.target] += 1;
            fanout += call.count;
        }
        in_range("route fanout", fanout, 0, 10_000)?;
    }
    let mut ready: Vec<_> = (0..routes.len()).filter(|&i| incoming[i] == 0).collect();
    let mut depth = vec![1; routes.len()];
    while let Some(i) = ready.pop() {
        for call in &calls[i] {
            let j = call.target;
            reachable[j] |= reachable[i] && call.probability_ppm > 0;
            depth[j] = depth[j].max(depth[i] + 1);
            if depth[j] > 64 {
                return Err(format!("journey exceeds 64 levels at {}", routes[j].name));
            }
            incoming[j] -= 1;
            if incoming[j] == 0 {
                ready.push(j);
            }
        }
    }
    if let Some(i) = incoming.iter().position(|&n| n > 0) {
        return Err(format!("call cycle reaches {}", routes[i].name));
    }
    Ok(reachable)
}

pub(super) fn parse(
    doc: &str,
    actors: &[Actor],
    routes: &[Route],
    baseline_only: bool,
) -> Result<Vec<Scenario>, String> {
    let mut file: File = decode(doc)?;
    // The full candidate file was validated against the proposed scene.
    // In particular a candidate outage can remove more replicas than the
    // old deployment ever had. None of those events run during fitting.
    if baseline_only {
        for s in &mut file.scenarios {
            s.events.clear();
        }
    }
    in_range("scenario count", file.scenarios.len(), 1, 128)?;
    let scenarios = indexed(file.scenarios, "scenarios", "scenario", |s| &s.name)?
        .into_iter()
        .map(|(name, (_, spec))| {
            spec.resolve(name.clone(), actors, routes)
                .map_err(|e| format!("{name}: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(scenarios)
}
