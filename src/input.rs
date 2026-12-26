//! Convert three kinds of names (actors, routes, journeys) to stable indices
//! before the kernel starts. Scenario call lists are indexed by global route.
use serde::{Deserialize, de::DeserializeOwned};
use serde_yaml_ng::Value;
use std::collections::BTreeMap;

mod scenarios;
mod scene;
pub(crate) mod timing;

pub use timing::{Distribution, Retry, duration_ms};

const DAY: u64 = 86_400_000;
const MILLION: u64 = 1_000_000;

#[derive(Debug, Clone)]
pub struct Model {
    pub actors: Vec<Actor>,
    pub routes: Vec<Route>,
    pub scenarios: Vec<Scenario>,
    pub calibration: crate::calibration::Options,
}

#[derive(Debug, Clone)]
pub struct Actor {
    pub name: String,
    pub replicas: usize,
    pub workers: usize,
    pub queue: Queue,
    kind: ActorKind,
    pub connections: Vec<Connection>,
}

#[derive(Debug, Clone, Copy)]
enum ActorKind {
    Service,
    Postgres { max_connections: usize },
}

impl Actor {
    pub fn is_database(&self) -> bool {
        matches!(self.kind, ActorKind::Postgres { .. })
    }
    pub fn max_connections(&self) -> Option<usize> {
        match self.kind {
            ActorKind::Service => None,
            ActorKind::Postgres { max_connections } => Some(max_connections),
        }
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

#[derive(Debug, Clone)]
pub struct Route {
    pub name: String,
    pub actor: usize,
    pub latency: Distribution,
    pub measurement: Option<timing::Measurement>,
    pub on_disconnect: Disconnect,
    exchange: Exchange,
}

#[derive(Debug, Clone, Copy)]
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

#[derive(Debug, Clone)]
pub struct Connection {
    pub target: usize,
    pub protocol: Protocol,
    pub pool: Pool,
    pub timeout_ms: u64,
    pub retry: Retry,
    pub balance: Balance,
    pub dns_ttl_ms: Option<u64>,
    pub network_ms: Distribution,
    pub propagate_deadline: bool,
    pub cancel_ms: u64,
}

impl Connection {
    pub fn attempt_budget_ms(&self) -> u64 {
        let n = self.retry.max_attempts;
        let backoff: u64 = (1..n).map(|k| self.retry.delay_ms(k, u64::MAX)).sum();
        self.timeout_ms * n as u64 + backoff
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, Deserialize)]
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
    LeastLoaded,
}

#[derive(Debug, Clone, Copy)]
pub struct Pool {
    pub size: usize,
    pub min_size: usize,
    pub idle_timeout_ms: Option<u64>,
    pub max_lifetime_ms: Option<u64>,
    pub idle_eviction: IdleEviction,
    pub reuse: Discipline,
    pub queue: Queue,
    pub acquire_timeout_ms: u64,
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
    pub name: String,
    pub duration_ms: u64,
    pub seed: u64,
    pub timing: Option<crate::calibration::Fit>,
    pub workload: Vec<Stream>,
    // Qualified entries and explicit aliases for graph queries, even for empty journeys.
    pub entries: BTreeMap<String, usize>,
    pub calls: Vec<Vec<Call>>,
    // Empty for ordinary fanout. Otherwise one gate per call declaration.
    pub gates: Vec<Vec<Gate>>,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone)]
pub struct Stream {
    pub entry: usize,
    pub rps: Distribution,
    pub window_ms: u64,
    pub deadline_ms: Option<u64>,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct Call {
    pub target: usize,
    pub connection: usize,
    pub count: usize,
    pub probability_ppm: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Gate {
    pub prerequisites: usize,
    pub unlocks: Vec<usize>,
    pub budget_before_ms: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct Event {
    pub actor: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    pub effect: Effect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, Deserialize)]
pub enum Effect {
    UnavailableReplicas(usize),
    LatencyMultiplier(u64),
    ExtraMs(u64),
    Workers(usize),
}

pub fn parse(scene: &str, scenarios: &str) -> Result<Model, String> {
    compile(scene, scenarios, false)
}

pub(crate) fn compile(scene: &str, scenarios: &str, baseline_only: bool) -> Result<Model, String> {
    let (actors, routes) = scene::parse(scene).map_err(|e| format!("scene: {e}"))?;
    let (scenarios, calibration) = scenarios::parse(scenarios, &actors, &routes, baseline_only)
        .map_err(|e| format!("scenarios: {e}"))?;
    let model = Model {
        actors,
        routes,
        scenarios,
        calibration,
    };
    crate::calibration::validate(&model)?;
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
                pending.extend(map.values());
            }
            Value::Sequence(items) => pending.extend(items),
            Value::Tagged(_) => return Err("YAML tags are unsupported".into()),
            Value::Null => return Err("omit optional fields instead of using null".into()),
            _ => {}
        }
    }
    serde_path_to_error::deserialize(doc).map_err(|e| e.to_string())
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

#[derive(Clone, Copy, Debug, Default, Deserialize)]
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

// Declarations are unordered. Preserve source positions for diagnostics
// and use lexical names for deterministic IDs, even on forward references.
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
