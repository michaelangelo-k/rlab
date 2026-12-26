//! Project a validated input graph into a portable document. Rendering reads
//! that same document and does not consult the model or the simulator again.
use crate::{
    experiment::grid::{Grid, Range},
    input::{Balance, Model, Protocol, Scenario},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

mod render;
pub use render::render;

#[derive(Serialize, Deserialize)]
struct Graph {
    scenarios: Vec<String>,
    journey: Option<String>,
    service: Option<String>,
    workload: Vec<Workload>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

#[derive(Serialize, Deserialize)]
struct Workload {
    scenario: String,
    route: String,
    start_ms: u64,
    end_ms: u64,
    min_rps: u64,
    max_rps: u64,
    deadline_ms: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Replicas {
    Fixed(usize),
    Range(Range),
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Receiver {
    Endpoint {
        endpoint_name: String,
        protocol: Protocol,
    },
    Operation {
        operation_name: String,
        protocol: Protocol,
    },
}

#[derive(Serialize, Deserialize)]
struct Node {
    id: String,
    kind: String,
    replicas: Replicas,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    instances: Vec<String>,
    workers: usize,
    max_connections: Option<usize>,
    routes: Vec<String>,
    #[serde(default)]
    declarations: Vec<Receiver>,
}

#[derive(Serialize, Deserialize)]
struct Pool {
    size: usize,
    min_size: usize,
    queue_capacity: usize,
    acquire_timeout_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct Edge {
    source: String,
    target: String,
    protocol: String,
    timeout_ms: u64,
    max_attempts: usize,
    balance: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pool: Option<Pool>,
    calls: Vec<Site>,
}

#[derive(Serialize, Deserialize)]
struct Site {
    scenario: String,
    source_route: String,
    target_route: String,
    step: usize,
    after_steps: Vec<usize>,
    count: usize,
    probability_ppm: u64,
}

#[derive(Default)]
struct Projection {
    workload: Vec<Workload>,
    routes: BTreeSet<usize>,
    calls: BTreeMap<(usize, usize), Vec<Site>>,
    order: Vec<(usize, usize)>,
    scenarios: Vec<String>,
}

impl Projection {
    fn visit(&mut self, model: &Model, s: &Scenario, root: Option<usize>, focus: Option<usize>) {
        self.scenarios.push(s.name.clone());
        let mut todo = VecDeque::new();
        for stream in &s.workload {
            if root.is_none_or(|r| r == stream.entry) {
                todo.push_back(stream.entry);
                if focus.is_none_or(|id| model.routes[stream.entry].actor == id) {
                    self.workload.push(Workload {
                        scenario: s.name.clone(),
                        route: model.routes[stream.entry].name.clone(),
                        min_rps: stream.rps.min(),
                        max_rps: stream.rps.max(),
                        start_ms: stream.start_ms,
                        end_ms: stream.end_ms,
                        deadline_ms: stream.deadline_ms,
                    });
                }
            }
        }
        // Breadth first from the workload ensures callers appear before
        // their dependencies. Visit a shared route only once per scenario.
        let mut seen = BTreeSet::new();
        let mut walk = |todo: &mut VecDeque<usize>| {
            while let Some(route) = todo.pop_front() {
                if !seen.insert(route) {
                    continue;
                }
                let src = &model.routes[route];
                if focus.is_none_or(|id| src.actor == id) {
                    self.routes.insert(route);
                }
                let mut after = vec![Vec::new(); s.calls[route].len()];
                for (i, gate) in s.gates[route].iter().enumerate() {
                    for &j in &gate.unlocks {
                        after[j].push(i)
                    }
                }
                for (i, call) in s.calls[route].iter().enumerate() {
                    todo.push_back(call.target);
                    let dst = &model.routes[call.target];
                    if focus.is_some_and(|id| src.actor != id && dst.actor != id) {
                        continue;
                    }
                    self.routes.extend([route, call.target]);
                    let key = (src.actor, call.connection);
                    self.calls
                        .entry(key)
                        .or_insert_with(|| {
                            self.order.push(key);
                            vec![]
                        })
                        .push(Site {
                            scenario: s.name.clone(),
                            source_route: src.name.clone(),
                            target_route: dst.name.clone(),
                            step: i,
                            after_steps: std::mem::take(&mut after[i]),
                            count: call.count,
                            probability_ppm: call.probability_ppm,
                        });
                }
            }
        };
        if let Some(first) = root {
            todo.push_back(first)
        }
        walk(&mut todo);
        if root.is_none() {
            // The unfiltered view includes configured, currently unused routes.
            todo.extend(0..model.routes.len());
            walk(&mut todo);
        }
    }
}

pub fn describe(
    scene: &str,
    scenarios: &str,
    scenario: Option<&str>,
    journey: Option<&str>,
    service: Option<&str>,
    expand_replicas: bool,
    include_pools: bool,
) -> Result<Value, String> {
    let grid = Grid::read(scene, &[])?;
    let model = grid.models(scenarios)?;
    project(
        &model,
        Some(&grid),
        scenario,
        journey,
        service,
        expand_replicas,
        include_pools,
    )
}

pub(crate) fn project(
    model: &Model,
    grid: Option<&Grid>,
    scenario: Option<&str>,
    journey: Option<&str>,
    service: Option<&str>,
    expand_replicas: bool,
    include_pools: bool,
) -> Result<Value, String> {
    let focus = service
        .map(|name| {
            model
                .actors
                .iter()
                .position(|a| a.name == name)
                .ok_or_else(|| format!("unknown service or database {name}"))
        })
        .transpose()?;
    let mut view = Projection::default();
    for s in &model.scenarios {
        if scenario.is_some_and(|name| name != s.name) {
            continue;
        }
        let root = if let Some(name) = journey {
            let Some(&id) = s.entries.get(name) else {
                continue;
            };
            Some(id)
        } else {
            None
        };
        view.visit(model, s, root, focus);
    }
    if view.scenarios.is_empty() {
        return Err("unknown scenario or journey".into());
    }
    if view.routes.is_empty() {
        return Err("selected service is outside this journey".into());
    }
    let mut routes = vec![Vec::new(); model.actors.len()];
    let mut declarations: Vec<Vec<Receiver>> = model.actors.iter().map(|_| Vec::new()).collect();
    let mut visible = BTreeSet::new();
    for &r in &view.routes {
        let route = &model.routes[r];
        routes[route.actor].push(route.name.clone());
        let local = route.name.split_once('.').unwrap().1.to_owned();
        let protocol = route.protocol();
        declarations[route.actor].push(match protocol {
            Protocol::Http1 => Receiver::Endpoint {
                endpoint_name: local,
                protocol,
            },
            Protocol::PostgresSimple => Receiver::Operation {
                operation_name: local,
                protocol,
            },
        });
        visible.insert(route.actor);
    }
    for (source, a) in model.actors.iter().enumerate() {
        for (index, c) in a.connections.iter().enumerate() {
            let key = (source, index);
            if journey.is_none()
                && focus.is_none_or(|f| source == f || c.target == f)
                && !view.calls.contains_key(&key)
            {
                view.order.push(key);
                visible.extend([source, c.target]);
            }
        }
    }
    let edges = view
        .order
        .into_iter()
        .map(|(source, index)| {
            let a = &model.actors[source];
            let c = &a.connections[index];
            Edge {
                source: a.name.clone(),
                target: model.actors[c.target].name.clone(),
                protocol: match c.protocol {
                    Protocol::Http1 => "http1",
                    Protocol::PostgresSimple => "postgres_simple",
                }
                .into(),
                balance: match c.balance {
                    Balance::RoundRobin => "round_robin",
                    Balance::Random => "random",
                    Balance::LeastLoaded => "least_loaded",
                }
                .into(),
                timeout_ms: c.timeout_ms,
                max_attempts: c.retry.max_attempts,
                pool: include_pools.then_some(Pool {
                    size: c.pool.size,
                    min_size: c.pool.min_size,
                    queue_capacity: c.pool.queue.capacity,
                    acquire_timeout_ms: c.pool.acquire_timeout_ms,
                }),
                calls: view.calls.remove(&(source, index)).unwrap_or_default(),
            }
        })
        .collect();
    let mut nodes = Vec::new();
    for index in visible {
        let a = &model.actors[index];
        let replicas = match grid.and_then(|grid| grid.range(&a.name)) {
            Some(r) if r.min != r.max => {
                if expand_replicas {
                    return Err(format!(
                        "select --replicas {}=N before expanding replicas",
                        a.name
                    ));
                }
                Replicas::Range(r)
            }
            _ => Replicas::Fixed(a.replicas),
        };
        let instances = if expand_replicas {
            (0..a.replicas).map(|i| format!("{}-{i}", a.name)).collect()
        } else {
            vec![]
        };
        nodes.push(Node {
            id: a.name.clone(),
            kind: if a.is_database() {
                "database"
            } else {
                "service"
            }
            .into(),
            replicas,
            instances,
            workers: a.workers,
            max_connections: a.max_connections(),
            declarations: std::mem::take(&mut declarations[index]),
            routes: std::mem::take(&mut routes[index]),
        });
    }
    serde_json::to_value(Graph {
        scenarios: view.scenarios,
        journey: journey.map(str::to_string),
        service: service.map(str::to_string),
        workload: view.workload,
        nodes,
        edges,
    })
    .map_err(|e| e.to_string())
}
