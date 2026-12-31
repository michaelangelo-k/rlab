//! Resolve labels to dense indices for execution. Stable IDs address draws
//! and comparisons across compilations, even when those indices change.
use serde::{Deserialize, de::DeserializeOwned};
use serde_yaml_ng::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod decimals;
mod scenarios;
mod scene;
pub(crate) mod timing;

pub use timing::{Distribution, Retry, duration_ps};

pub const MS: u64 = 1_000_000_000;
pub const SECOND: u64 = 1000 * MS;
pub const RANKS: u64 = 1_000_000_000_000;
pub const DAY: u64 = 86_400 * SECOND;
/// Exact decimal milliseconds, including time totals wider than a timestamp.
pub fn ms(ps: impl Into<u128>) -> String {
    let ps = ps.into();
    let unit = u128::from(MS);
    let whole = ps / unit;
    let fraction = ps % unit;
    if fraction == 0 {
        return whole.to_string();
    }
    format!("{whole}.{fraction:09}")
        .trim_end_matches('0')
        .to_owned()
}
const MILLION: u64 = 1_000_000;

#[derive(Debug, Clone)]
pub struct Model {
    pub actors: Vec<Actor>,
    pub routes: Vec<Route>,
    pub scenarios: Vec<Scenario>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub id: String,
    pub name: String,
    pub replicas: usize,
    pub workers: usize,
    pub queue: Queue,
    max_connections: Option<usize>,
    pub connections: Vec<Connection>,
}

impl Actor {
    pub fn is_database(&self) -> bool {
        self.max_connections.is_some()
    }
    pub fn max_connections(&self) -> Option<usize> {
        self.max_connections
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Queue {
    pub capacity: usize,
    #[serde(default)]
    pub discipline: Discipline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Discipline {
    #[default]
    Fifo,
    Lifo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub id: String,
    pub name: String,
    pub actor: usize,
    pub latency: Distribution,
    pub measurement: timing::Measurement,
    pub on_disconnect: Disconnect,
    exchange: Exchange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exchange {
    Http1 { response_class: HttpClass },
    PostgresSimple,
}

impl Route {
    pub fn protocol(&self) -> Protocol {
        match self.exchange {
            Exchange::Http1 { .. } => Protocol::Http1,
            Exchange::PostgresSimple => Protocol::PostgresSimple,
        }
    }
    pub fn response_class(&self) -> Option<HttpClass> {
        match self.exchange {
            Exchange::Http1 { response_class } => Some(response_class),
            Exchange::PostgresSimple => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disconnect {
    #[default]
    Cancel,
    Continue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub key: u64,
    pub target: usize,
    pub protocol: Protocol,
    pub pool: Pool,
    pub timeout_ps: u64,
    pub retry: Retry,
    pub balance: Balance,
    pub dns_ttl_ps: Option<u64>,
    pub network_ps: Distribution,
    pub propagate_deadline: bool,
    pub cancel_ps: u64,
}

impl Connection {
    fn qualify(&self, m: &Model, mut label: String) -> String {
        let a = &m.actors[self.target];
        if a.is_database()
            && m.routes
                .iter()
                .any(|r| r.actor == self.target && r.protocol() == Protocol::Http1)
        {
            label.push_str(match self.protocol {
                Protocol::Http1 => "#http1",
                Protocol::PostgresSimple => "#postgres_simple",
            });
        }
        label
    }
    pub fn target_label(&self, m: &Model) -> String {
        self.qualify(m, m.actors[self.target].name.clone())
    }
    pub fn target_identity(&self, m: &Model) -> String {
        format!(
            "{}#{}",
            m.actors[self.target].id,
            crate::observation::protocol(self.protocol)
        )
    }

    pub fn attempt_budget_ps(&self) -> u64 {
        let n = self.retry.max_attempts;
        let backoff: u64 = (1..n).map(|k| self.retry.delay_ps(k, u64::MAX)).sum();
        self.timeout_ps * n as u64 + backoff
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Http1,
    PostgresSimple,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Balance {
    #[default]
    RoundRobin,
    Random,
    LeastOutstandingRequests,
}

#[derive(Debug, Clone, Copy, Eq)]
pub struct Pool {
    pub size: usize,
    pub min_size: usize,
    pub idle_timeout_ps: Option<u64>,
    pub max_lifetime_ps: Option<u64>,
    pub idle_eviction: IdleEviction,
    pub reuse: Discipline,
    pub queue: Queue,
    pub acquire_timeout_ps: u64,
}

impl Pool {
    // The graph shows the declared acquire timeout even for a pool
    // without waiters. Only a queued request can start that timer.
    fn policy(self) -> impl Eq {
        let Self {
            size,
            min_size,
            idle_timeout_ps,
            max_lifetime_ps,
            idle_eviction,
            reuse,
            queue,
            acquire_timeout_ps,
        } = self;
        (
            size,
            min_size,
            idle_timeout_ps,
            max_lifetime_ps,
            idle_eviction,
            reuse,
            queue,
            (queue.capacity > 0).then_some(acquire_timeout_ps),
        )
    }
}

impl PartialEq for Pool {
    fn eq(&self, other: &Self) -> bool {
        self.policy() == other.policy()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdleEviction {
    #[default]
    Excess,
    All,
}

#[derive(Debug, Clone)]
pub struct Scenario {
    pub pattern: crate::traffic::Pattern,
    pub burst_gap_ps: Option<u64>,
    pub compare: bool,
    pub name: String,
    pub duration_ps: u64,
    pub seed: u64,
    pub timing: Option<crate::calibration::Fit>,
    pub workload: Vec<Stream>,
    // Qualified entries and explicit aliases for graph queries, even for empty journeys.
    pub entries: BTreeMap<String, usize>,
    // Keep the original declarations for graph queries only on routes
    // whose executable steps differ from their structural graph.
    declarations: BTreeMap<usize, DeclaredSteps>,
    pub calls: Vec<Vec<Call>>,
    pub call_ids: Vec<Vec<String>>,
    // Empty for ordinary fanout. Otherwise one gate per call declaration.
    pub gates: Vec<Vec<Gate>>,
    pub events: Vec<Event>,
    // A worker limit at normal capacity needs no scheduled transition.
    // The same declared limit can reduce capacity in another deployment.
    skipped_worker_limits: Vec<Event>,
}

#[derive(Debug, Clone)]
struct DeclaredSteps {
    calls: Vec<Call>,
    ids: Vec<String>,
    gates: Vec<Gate>,
}

impl Scenario {
    pub(crate) fn comparison_events(&self) -> impl Iterator<Item = &Event> {
        self.events.iter().chain(&self.skipped_worker_limits)
    }

    pub fn declared_steps(&self, route: usize) -> (&[Call], &[String], &[Gate]) {
        match self.declarations.get(&route) {
            Some(d) => (&d.calls, &d.ids, &d.gates),
            None => (
                &self.calls[route],
                &self.call_ids[route],
                &self.gates[route],
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    pub id: String,
    pub key: u64,
    pub entry: usize,
    pub rps: Distribution,
    pub window_ps: u64,
    pub timeout_ps: Option<u64>,
    pub start_ps: u64,
    pub end_ps: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Call {
    pub key: u64,
    pub target: usize,
    pub connection: usize,
    pub count: usize,
    pub probability_ppm: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gate {
    pub prerequisites: usize,
    pub unlocks: Vec<usize>,
    pub budget_before_ps: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub actor: usize,
    pub start_ps: u64,
    pub end_ps: u64,
    pub effect: Effect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, Deserialize)]
pub enum Effect {
    UnavailableReplicas(usize),
    LatencyMultiplier(u64),
    ExtraPs(u64),
    Workers(usize),
}

pub fn parse(scene: &str, scenarios: &str) -> Result<Model, String> {
    compile(scene, scenarios, false)
}

pub(crate) fn compile(scene: &str, scenarios: &str, baseline_only: bool) -> Result<Model, String> {
    let (actors, routes) = scene::parse(scene).map_err(|e| format!("scene: {e}"))?;
    finish(actors, routes, scenarios, baseline_only)
}

/// Scene-local references have already been resolved. Bind the shared
/// scenarios and checks in the candidate's vocabulary, even for name swaps.
pub(crate) fn compile_baseline(
    scene: &str,
    scenarios: &str,
    candidate: &Model,
    baseline_only: bool,
) -> Result<Model, String> {
    let (mut actors, mut routes) =
        scene::parse(scene).map_err(|e| format!("baseline_scene: {e}"))?;
    let actor_names: BTreeMap<_, _> = candidate.actors.iter().map(|a| (&a.id, &a.name)).collect();
    let route_names: BTreeMap<_, _> = candidate.routes.iter().map(|r| (&r.id, &r.name)).collect();
    // Reserve the entire candidate vocabulary, even for IDs missing in
    // this scene. '@' cannot occur in a declared name, so a baseline-only
    // resource can never satisfy a shared reference by accident.
    let claimed: BTreeSet<_> = actor_names
        .values()
        .chain(route_names.values())
        .copied()
        .collect();
    for a in &mut actors {
        if let Some(name) = actor_names.get(&a.id) {
            a.name.clone_from(name);
        } else if claimed.contains(&a.name) {
            a.name.push_str("@baseline");
        }
    }
    for r in &mut routes {
        if let Some(name) = route_names.get(&r.id) {
            r.name.clone_from(name);
        } else {
            // Requalify retired operations after renaming their owner.
            let (_, local) = r.name.split_once('.').expect("qualified route");
            r.name = format!("{}.{local}", actors[r.actor].name);
            if claimed.contains(&r.name) {
                r.name.push_str("@baseline");
            }
        }
    }
    finish(actors, routes, scenarios, baseline_only).map_err(|e| format!("baseline_scene: {e}"))
}

fn finish(
    actors: Vec<Actor>,
    routes: Vec<Route>,
    scenarios: &str,
    baseline_only: bool,
) -> Result<Model, String> {
    let scenarios = scenarios::parse(scenarios, &actors, &routes, baseline_only)
        .map_err(|e| format!("scenarios: {e}"))?;
    let model = Model {
        actors,
        routes,
        scenarios,
    };
    Ok(model)
}

// serde_yaml_ng's Value mapping rejects duplicate keys, including entries
// that deserializing straight into a BTreeMap would silently overwrite.
pub(crate) fn decode<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    if text.len() > 4 * 1024 * 1024 {
        return Err("YAML exceeds 4 MiB".into());
    }
    let doc: Value = serde_yaml_ng::from_str(text).map_err(|e| e.to_string())?;
    let mut pending = vec![&doc];
    while let Some(node) = pending.pop() {
        match node {
            Value::Mapping(map) => {
                if map.keys().any(|key| !key.is_string()) {
                    return Err("YAML keys must be strings".into());
                }
                for key in [
                    "id",
                    "name",
                    "operation_name",
                    "endpoint_name",
                    "target",
                    "alias",
                    "journey",
                    "entry",
                ] {
                    if map.get(key).is_some_and(|v| !v.is_string()) {
                        return Err(format!("{key} must be a string"));
                    }
                }
                // Deserializing straight to Vec<String> would turn a YAML
                // number or boolean into a valid-looking call reference.
                if let Some(after) = map.get("after")
                    && !after
                        .as_sequence()
                        .is_some_and(|ids| ids.iter().all(Value::is_string))
                {
                    return Err("after must be a list of string call IDs".into());
                }
                pending.extend(map.values());
            }
            Value::Sequence(items) => pending.extend(items),
            Value::Tagged(_) => return Err("YAML tags are unsupported".into()),
            Value::Null => return Err("omit optional fields instead of using null".into()),
            _ => {}
        }
    }
    // Decode from the original lexemes. The structural pass above checks duplicate
    // keys and tags. Converting a decimal duration through f64 loses picoseconds.
    serde_path_to_error::deserialize(serde_yaml_ng::Deserializer::from_str(text))
        .map_err(|e| e.to_string())
}

fn name_ok(name: &str) -> Result<(), String> {
    if !(1..=96).contains(&name.len())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(format!(
            "invalid name {name:?}, use 1–96 letters, digits, '_' or '-'"
        ));
    }
    Ok(())
}

fn in_range<T: PartialOrd + std::fmt::Display>(
    name: &str,
    value: T,
    low: T,
    high: T,
) -> Result<T, String> {
    if value < low || value > high {
        return Err(format!("{name} must be in {low}..={high}, got {value}"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
pub enum HttpClass {
    #[default]
    #[serde(rename = "2xx")]
    Ok,
    #[serde(rename = "3xx")]
    Redirect,
    #[serde(rename = "4xx")]
    ClientError,
    #[serde(rename = "5xx")]
    ServerError,
}

// The full ID is retained for validation and matching. Only random draws
// use this fixed-width key. No valid component can contain a NUL delimiter.
fn id_key(parts: &[&str]) -> u64 {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    u64::from_be_bytes(hash.finalize()[..8].try_into().unwrap())
}

// Preserve source positions for diagnostics, even after sorting by ID.
fn indexed<T>(
    items: Vec<T>,
    collection: &str,
    kind: &str,
    name: impl Fn(&T) -> &str,
) -> Result<BTreeMap<String, (usize, T)>, String> {
    let mut index = BTreeMap::new();
    for (i, item) in items.into_iter().enumerate() {
        let key = name(&item).to_owned();
        name_ok(&key).map_err(|e| format!("{collection}[{i}]: {e}"))?;
        if let Some((first, _)) = index.insert(key.clone(), (i, item)) {
            return Err(format!(
                "duplicate {kind} {key} at {collection}[{first}] and {collection}[{i}]"
            ));
        }
    }
    Ok(index)
}
