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
    scenario_info: BTreeMap<String, Value>,
    scenarios: Vec<String>,
    journey: Option<String>,
    service: Option<String>,
    workload: Vec<Workload>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

#[derive(Serialize, Deserialize)]
struct Workload {
    id: String,
    route_id: String,
    scenario: String,
    route: String,
    start_ps: u64,
    end_ps: u64,
    min_rps: u64,
    max_rps: u64,
    timeout_ps: Option<u64>,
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
    actor_id: String,
    route_ids: Vec<String>,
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
    acquire_timeout_ps: u64,
}

#[derive(Serialize, Deserialize)]
struct Edge {
    source_id: String,
    target_id: String,
    source: String,
    target: String,
    protocol: String,
    timeout_ps: u64,
    max_attempts: usize,
    balance: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pool: Option<Pool>,
    calls: Vec<Site>,
}

#[derive(Serialize, Deserialize)]
struct Site {
    id: String,
    source_route_id: String,
    target_route_id: String,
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
                        id: stream.id.clone(),
                        route_id: model.routes[stream.entry].id.clone(),
                        scenario: s.name.clone(),
                        route: model.routes[stream.entry].name.clone(),
                        min_rps: stream.rps.min(),
                        max_rps: stream.rps.max(),
                        start_ps: stream.start_ps,
                        end_ps: stream.end_ps,
                        timeout_ps: stream.timeout_ps,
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
                let (calls, ids, gates) = s.declared_steps(route);
                let mut after = vec![Vec::new(); calls.len()];
                for (i, gate) in gates.iter().enumerate() {
                    for &j in &gate.unlocks {
                        after[j].push(i)
                    }
                }
                for (i, call) in calls.iter().enumerate() {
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
                            id: ids[i].clone(),
                            source_route_id: src.id.clone(),
                            target_route_id: dst.id.clone(),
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
    let mut route_ids = vec![Vec::new(); model.actors.len()];
    let mut routes = vec![Vec::new(); model.actors.len()];
    let mut declarations: Vec<Vec<Receiver>> = model.actors.iter().map(|_| Vec::new()).collect();
    let mut visible = BTreeSet::new();
    for &r in &view.routes {
        let route = &model.routes[r];
        route_ids[route.actor].push(route.id.clone());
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
                source_id: a.id.clone(),
                target_id: model.actors[c.target].id.clone(),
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
                    Balance::LeastOutstandingRequests => "least_outstanding_requests",
                }
                .into(),
                timeout_ps: c.timeout_ps,
                max_attempts: c.retry.max_attempts,
                pool: include_pools.then_some(Pool {
                    size: c.pool.size,
                    min_size: c.pool.min_size,
                    queue_capacity: c.pool.queue.capacity,
                    acquire_timeout_ps: c.pool.acquire_timeout_ps,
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
            actor_id: a.id.clone(),
            route_ids: std::mem::take(&mut route_ids[index]),
            id: a.name.clone(),
            kind: if a.is_database()
                && model
                    .routes
                    .iter()
                    .any(|r| r.actor == index && r.protocol() == Protocol::Http1)
            {
                "mixed"
            } else if a.is_database() {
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
        scenario_info: model
            .scenarios
            .iter()
            .map(|s| {
                (
                    s.name.clone(),
                    serde_json::json!({"duration_ps":s.duration_ps,"streams":s.workload.len()}),
                )
            })
            .collect(),
        scenarios: view.scenarios,
        journey: journey.map(str::to_string),
        service: service.map(str::to_string),
        workload: view.workload,
        nodes,
        edges,
    })
    .map_err(|e| e.to_string())
}
