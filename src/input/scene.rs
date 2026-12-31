use super::*;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene {
    actors: Vec<Declaration>,
}

fn one() -> NonZeroUsize {
    NonZeroUsize::MIN
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Declaration {
    id: String,
    name: String,
    #[serde(default = "one")]
    replicas: NonZeroUsize,
    workers: NonZeroUsize,
    #[serde(default)]
    queue: Queue,
    #[serde(default)]
    routes: Vec<Endpoint>,
    #[serde(default)]
    operations: Vec<Query>,
    max_connections: Option<NonZeroUsize>,
    #[serde(default)]
    connections: Vec<Link>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    id: String,
    endpoint_name: String,
    protocol: Protocol,
    #[serde(default)]
    response_class: HttpClass,
    latency_ms: timing::Measurement,
    #[serde(default)]
    on_disconnect: Disconnect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    id: String,
    operation_name: String,
    protocol: Protocol,
    latency_ms: timing::Measurement,
    #[serde(default)]
    on_disconnect: Disconnect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    target: String,
    protocol: Protocol,
    #[serde(rename = "timeout_ms", deserialize_with = "timing::millis")]
    timeout_ps: u64,
    pool: PoolSpec,
    #[serde(default)]
    retry: Retry,
    #[serde(default)]
    balance: Balance,
    #[serde(default)]
    network_ms: timing::Delays,
    #[serde(
        rename = "dns_ttl_ms",
        deserialize_with = "timing::optional_millis",
        default
    )]
    dns_ttl_ps: Option<u64>,
    #[serde(default)]
    propagate_deadline: bool,
    #[serde(default)]
    #[serde(rename = "cancel_ms", deserialize_with = "timing::millis")]
    cancel_ps: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PoolSpec {
    size: usize,
    #[serde(default)]
    min_size: usize,
    #[serde(
        rename = "idle_timeout_ms",
        deserialize_with = "timing::optional_millis",
        default
    )]
    idle_timeout_ps: Option<u64>,
    #[serde(
        rename = "max_lifetime_ms",
        deserialize_with = "timing::optional_millis",
        default
    )]
    max_lifetime_ps: Option<u64>,
    idle_eviction: Option<IdleEviction>,
    reuse: Option<Discipline>,
    #[serde(default)]
    queue_capacity: usize,
    #[serde(default)]
    discipline: Discipline,
    #[serde(
        rename = "acquire_timeout_ms",
        deserialize_with = "timing::optional_millis",
        default
    )]
    acquire_timeout_ps: Option<u64>,
}

impl Queue {
    fn checked(self, field: &str) -> Result<Self, String> {
        let capacity = in_range(field, self.capacity, 0, 1_000_000)?;
        // The first and last waiter coincide until two can wait together.
        Ok(Self {
            capacity,
            discipline: if capacity < 2 {
                Discipline::Fifo
            } else {
                self.discipline
            },
        })
    }
}

impl Link {
    fn resolve(
        self,
        target: usize,
        source_id: &str,
        target_id: &str,
    ) -> Result<Connection, String> {
        let timeout_ps = timing::check_duration("timeout_ms", self.timeout_ps, 1, DAY)?;
        let acquire_timeout_ps = timing::check_duration(
            "pool.acquire_timeout_ms",
            self.pool.acquire_timeout_ps.unwrap_or(timeout_ps),
            1,
            DAY,
        )?;
        if let Some(ttl) = self.dns_ttl_ps {
            timing::check_duration("dns_ttl_ms", ttl, 0, DAY)?;
        }
        let size = in_range("pool.size", self.pool.size, 1, 1_000_000)?;
        if let Some(ms) = self.pool.idle_timeout_ps {
            timing::check_duration("pool.idle_timeout_ms", ms, 1, DAY)?;
        } else if self.pool.idle_eviction.is_some() {
            return Err("pool.idle_eviction requires idle_timeout_ms".into());
        }
        if let Some(ms) = self.pool.max_lifetime_ps {
            timing::check_duration("pool.max_lifetime_ms", ms, 1, DAY)?;
        }
        let queue = Queue {
            capacity: self.pool.queue_capacity,
            discipline: self.pool.discipline,
        }
        .checked("pool.queue_capacity")?;
        let min_size = in_range("pool.min_size", self.pool.min_size, 0, size)?;
        let eviction = self.pool.idle_eviction.unwrap_or_default();
        // Age expiry runs first and measures from open, never later than
        // the idle interval's start. Excess eviction needs room above min.
        let idle_timeout_ps = self.pool.idle_timeout_ps.filter(|&idle| {
            self.pool.max_lifetime_ps.is_none_or(|age| idle < age)
                && (eviction == IdleEviction::All || min_size < size)
        });
        let protocol = match self.protocol {
            Protocol::Http1 => "http1",
            Protocol::PostgresSimple => "postgres_simple",
        };
        Ok(Connection {
            key: id_key(&["pool", source_id, target_id, protocol]),
            target,
            protocol: self.protocol,
            timeout_ps,
            pool: Pool {
                size,
                min_size,
                idle_timeout_ps,
                max_lifetime_ps: self.pool.max_lifetime_ps,
                idle_eviction: if min_size > 0 && idle_timeout_ps.is_some() {
                    eviction
                } else {
                    IdleEviction::Excess
                },
                reuse: self
                    .pool
                    .reuse
                    .filter(|_| size > 1)
                    .unwrap_or(Discipline::Lifo),
                queue,
                acquire_timeout_ps,
            },
            retry: self.retry.checked()?,
            balance: self.balance,
            dns_ttl_ps: self.dns_ttl_ps.filter(|&ttl| ttl != 0),
            network_ps: self
                .network_ms
                .compile_delay()
                .map_err(|e| format!("network_ms: {e}"))?,
            propagate_deadline: self.propagate_deadline,
            cancel_ps: timing::check_duration("cancel_ms", self.cancel_ps, 0, DAY)?,
        })
    }
}

fn check_protocol(actual: Protocol, expected: Protocol, location: &str) -> Result<(), String> {
    match (actual, expected) {
        (Protocol::Http1, Protocol::Http1)
        | (Protocol::PostgresSimple, Protocol::PostgresSimple) => Ok(()),
        (Protocol::Http1, Protocol::PostgresSimple) => Err(format!(
            "{location}.protocol: got http1, PostgreSQL operations require postgres_simple"
        )),
        (Protocol::PostgresSimple, Protocol::Http1) => Err(format!(
            "{location}.protocol: got postgres_simple, service endpoints require http1"
        )),
    }
}

fn identified<T>(
    items: Vec<T>,
    collection: &str,
    kind: &str,
    name: impl Fn(&T) -> &str,
    id: impl Fn(&T) -> &str,
) -> Result<Vec<(usize, T)>, String> {
    let mut names = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        let label = name(item);
        name_ok(label).map_err(|e| format!("{collection}[{i}]: {e}"))?;
        if let Some(first) = names.insert(label, i) {
            return Err(format!(
                "duplicate {kind} {label} at {collection}[{first}] and {collection}[{i}]"
            ));
        }
    }
    Ok(indexed(items, collection, &format!("{kind} id"), id)?
        .into_values()
        .collect())
}

pub(super) fn parse(doc: &str) -> Result<(Vec<Actor>, Vec<Route>), String> {
    let mut tree: Value = decode(doc)?;
    decimals::preserve(doc, &mut tree)?;
    let scene: Scene = decode(&serde_json::to_string(&tree).map_err(|e| e.to_string())?)?;
    let declarations = identified(scene.actors, "actors", "actor", |a| &a.name, |a| &a.id)?;
    if !declarations.iter().any(|(_, a)| !a.routes.is_empty()) {
        return Err("at least one service route is required".into());
    }
    let ids: BTreeMap<_, _> = declarations
        .iter()
        .enumerate()
        .map(|(i, (_, a))| {
            (
                a.name.clone(),
                (
                    i,
                    a.id.clone(),
                    !a.routes.is_empty(),
                    !a.operations.is_empty(),
                ),
            )
        })
        .collect();
    let mut actors = Vec::new();
    let mut routes = Vec::new();
    for (i, s) in declarations {
        let path = format!("actors[{i}]");
        let actor = actors.len();
        if s.operations.is_empty() == s.max_connections.is_some() {
            return Err(format!(
                "{path}: PostgreSQL operations require max_connections, and only PostgreSQL accepts it"
            ));
        }
        if s.routes.is_empty() && s.operations.is_empty() {
            return Err(format!("{} needs at least one route or operation", s.name));
        }
        let mut connections = BTreeMap::new();
        for (j, link) in s.connections.into_iter().enumerate() {
            let field = format!("{path}.connections[{j}]");
            let destination = link.target.clone();
            let &(target, ref tid, http, pg) = ids
                .get(&destination)
                .ok_or_else(|| format!("{field}: unknown connection target {destination}"))?;
            if !http || !pg {
                check_protocol(
                    link.protocol,
                    if http {
                        Protocol::Http1
                    } else {
                        Protocol::PostgresSimple
                    },
                    &field,
                )?;
            }
            let key = (target, link.protocol);
            let edge = link
                .resolve(target, &s.id, tid)
                .map_err(|e| format!("{field} ({} -> {destination}): {e}", s.name))?;
            if connections.insert(key, edge).is_some() {
                return Err(format!(
                    "{field}: duplicate connection target {destination} and protocol"
                ));
            }
        }
        let mut names = BTreeSet::new();
        let mut operations = BTreeMap::new();
        let mut add = |id: String,
                       name: String,
                       measurement: timing::Measurement,
                       on_disconnect,
                       exchange|
         -> Result<(), String> {
            let label = format!("{}.{name}", s.name);
            if !names.insert(name) {
                return Err(format!("{path}: duplicate operation name {label}"));
            }
            let latency = measurement.compile(measurement.upper(), timing::Curve::Exponential)?;
            let r = Route {
                id: format!("{}.{}", s.id, id),
                actor,
                name: label,
                latency,
                measurement,
                on_disconnect,
                exchange,
            };
            if operations.insert(id, r).is_some() {
                return Err(format!("{path}: duplicate operation id"));
            }
            Ok(())
        };
        for (j, op) in identified(
            s.routes,
            &format!("{path}.routes"),
            "endpoint",
            |op| &op.endpoint_name,
            |op| &op.id,
        )? {
            check_protocol(op.protocol, Protocol::Http1, &format!("{path}.routes[{j}]"))?;
            add(
                op.id,
                op.endpoint_name,
                op.latency_ms,
                op.on_disconnect,
                Exchange::Http1 {
                    response_class: op.response_class,
                },
            )?;
        }
        for (j, op) in identified(
            s.operations,
            &format!("{path}.operations"),
            "operation",
            |op| &op.operation_name,
            |op| &op.id,
        )? {
            check_protocol(
                op.protocol,
                Protocol::PostgresSimple,
                &format!("{path}.operations[{j}]"),
            )?;
            add(
                op.id,
                op.operation_name,
                op.latency_ms,
                op.on_disconnect,
                Exchange::PostgresSimple,
            )?;
        }
        routes.extend(operations.into_values());
        actors.push(Actor {
            id: s.id,
            name: s.name,
            replicas: in_range("replicas", s.replicas.get(), 1, 100_000)?,
            workers: in_range("workers", s.workers.get(), 1, 1_000_000)?,
            queue: s.queue.checked("queue.capacity")?,
            max_connections: s
                .max_connections
                .map(|v| in_range("max_connections", v.get(), 1, 1_000_000))
                .transpose()?,
            connections: connections.into_values().collect(),
        });
    }
    in_range("route count", routes.len(), 1, 4096)?;
    in_range(
        "total replicas",
        actors.iter().map(|a| a.replicas).sum::<usize>(),
        1,
        100_000,
    )?;
    in_range(
        "total pools",
        actors
            .iter()
            .map(|a| a.replicas * a.connections.len())
            .sum::<usize>(),
        0,
        100_000,
    )?;
    in_range(
        "total minimum sessions",
        actors
            .iter()
            .flat_map(|a| a.connections.iter().map(|c| a.replicas * c.pool.min_size))
            .sum::<usize>(),
        0,
        1_000_000,
    )?;
    Ok((actors, routes))
}
