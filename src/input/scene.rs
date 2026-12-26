use super::timing::{Latency, Values};
use super::*;
use std::collections::BTreeMap;
use std::num::NonZeroUsize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene {
    actors: Vec<Declaration>,
}

#[derive(Deserialize)]
#[serde(try_from = "serde_yaml_ng::Mapping")]
enum Declaration {
    Service(Service),
    Postgres(Database),
}

// Serde's internally tagged representation drops the nested field path
// when decoding a variant. Dispatch on the tag before decoding its fields.
impl TryFrom<serde_yaml_ng::Mapping> for Declaration {
    type Error = String;

    fn try_from(mut fields: serde_yaml_ng::Mapping) -> Result<Self, String> {
        let kind = fields.remove("type").ok_or("missing field `type`")?;
        let body = Value::Mapping(fields);
        match kind.as_str() {
            Some("service") => serde_path_to_error::deserialize(body)
                .map(Self::Service)
                .map_err(|e| e.to_string()),
            Some("postgres") => serde_path_to_error::deserialize(body)
                .map(Self::Postgres)
                .map_err(|e| e.to_string()),
            _ => Err(format!(
                "invalid type {kind:?}, expected service or postgres"
            )),
        }
    }
}

impl Declaration {
    fn name(&self) -> &str {
        match self {
            Self::Service(s) => &s.name,
            Self::Postgres(db) => &db.name,
        }
    }

    fn protocol(&self) -> Protocol {
        match self {
            Self::Service(_) => Protocol::Http1,
            Self::Postgres(_) => Protocol::PostgresSimple,
        }
    }
}

fn one() -> NonZeroUsize {
    NonZeroUsize::MIN
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Service {
    name: String,
    #[serde(default = "one")]
    replicas: NonZeroUsize,
    workers: NonZeroUsize,
    #[serde(default)]
    queue: Queue,
    routes: Vec<Endpoint>,
    #[serde(default)]
    connections: Vec<Link>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Database {
    name: String,
    #[serde(default = "one")]
    replicas: NonZeroUsize,
    workers: NonZeroUsize,
    #[serde(default)]
    queue: Queue,
    operations: Vec<Query>,
    max_connections: NonZeroUsize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Endpoint {
    endpoint_name: String,
    protocol: Protocol,
    #[serde(default)]
    response_class: HttpClass,
    latency_ms: Option<timing::Measurement>,
    local_work_ms: Option<Latency>,
    #[serde(default)]
    on_disconnect: Disconnect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    operation_name: String,
    protocol: Protocol,
    latency_ms: Option<timing::Measurement>,
    local_work_ms: Option<Latency>,
    #[serde(default)]
    on_disconnect: Disconnect,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    target: String,
    protocol: Protocol,
    timeout_ms: u64,
    pool: PoolSpec,
    #[serde(default)]
    retry: Retry,
    #[serde(default)]
    balance: Balance,
    #[serde(default)]
    network_ms: Values,
    dns_ttl_ms: Option<u64>,
    #[serde(default)]
    propagate_deadline: bool,
    #[serde(default)]
    cancel_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PoolSpec {
    size: usize,
    #[serde(default)]
    min_size: usize,
    idle_timeout_ms: Option<u64>,
    max_lifetime_ms: Option<u64>,
    idle_eviction: Option<IdleEviction>,
    reuse: Option<Discipline>,
    #[serde(default)]
    queue_capacity: usize,
    #[serde(default)]
    discipline: Discipline,
    acquire_timeout_ms: Option<u64>,
}

impl Link {
    fn resolve(self, target: usize) -> Result<Connection, String> {
        let timeout_ms = in_range("timeout_ms", self.timeout_ms, 1, DAY)?;
        let acquire_timeout_ms = in_range(
            "pool.acquire_timeout_ms",
            self.pool.acquire_timeout_ms.unwrap_or(timeout_ms),
            1,
            DAY,
        )?;
        if let Some(ttl) = self.dns_ttl_ms {
            in_range("dns_ttl_ms", ttl, 0, DAY)?;
        }
        let size = in_range("pool.size", self.pool.size, 1, 1_000_000)?;
        if let Some(ms) = self.pool.idle_timeout_ms {
            in_range("pool.idle_timeout_ms", ms, 1, DAY)?;
        } else if self.pool.idle_eviction.is_some() {
            return Err("pool.idle_eviction requires idle_timeout_ms".into());
        }
        if let Some(ms) = self.pool.max_lifetime_ms {
            in_range("pool.max_lifetime_ms", ms, 1, DAY)?;
        }
        let queue = Queue {
            capacity: in_range(
                "pool.queue_capacity",
                self.pool.queue_capacity,
                0,
                1_000_000,
            )?,
            discipline: self.pool.discipline,
        };
        Ok(Connection {
            target,
            protocol: self.protocol,
            timeout_ms,
            pool: Pool {
                size,
                min_size: in_range("pool.min_size", self.pool.min_size, 0, size)?,
                idle_timeout_ms: self.pool.idle_timeout_ms,
                max_lifetime_ms: self.pool.max_lifetime_ms,
                idle_eviction: self.pool.idle_eviction.unwrap_or_default(),
                reuse: self.pool.reuse.unwrap_or(Discipline::Lifo),
                queue,
                acquire_timeout_ms,
            },
            retry: self.retry.checked()?,
            balance: self.balance,
            dns_ttl_ms: self.dns_ttl_ms,
            network_ms: self
                .network_ms
                .compile(DAY)
                .map_err(|e| format!("network_ms: {e}"))?,
            propagate_deadline: self.propagate_deadline,
            cancel_ms: in_range("cancel_ms", self.cancel_ms, 0, DAY)?,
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

pub(super) fn parse(doc: &str) -> Result<(Vec<Actor>, Vec<Route>), String> {
    let scene: Scene = decode(doc)?;
    let mut declarations: Vec<_> = indexed(scene.actors, "actors", "actor", Declaration::name)?
        .into_values()
        .collect();
    // Stable sort preserves the existing service-first, then database ID order.
    declarations.sort_by_key(|(_, a)| matches!(a, Declaration::Postgres(_)));
    if !matches!(declarations.first(), Some((_, Declaration::Service(_)))) {
        return Err("at least one service is required".into());
    }
    let ids: BTreeMap<_, _> = declarations
        .iter()
        .enumerate()
        .map(|(id, (_, a))| (a.name().to_owned(), (id, a.protocol())))
        .collect();
    let mut actors = Vec::with_capacity(ids.len());
    let mut routes = Vec::new();
    for (i, declaration) in declarations {
        let path = format!("actors[{i}]");
        let actor = actors.len();
        let start = routes.len();
        let compiled = match declaration {
            Declaration::Service(s) => {
                let mut connections = Vec::with_capacity(s.connections.len());
                for (destination, (j, link)) in indexed(
                    s.connections,
                    &format!("{path}.connections"),
                    "connection target",
                    |l| &l.target,
                )? {
                    let field = format!("{path}.connections[{j}]");
                    let &(target, protocol) = ids.get(&destination).ok_or_else(|| {
                        format!(
                            "{field}: {}: unknown connection target {destination}",
                            s.name
                        )
                    })?;
                    check_protocol(link.protocol, protocol, &field)
                        .map_err(|e| format!("{e} ({} -> {destination})", s.name))?;
                    connections.push(
                        link.resolve(target)
                            .map_err(|e| format!("{field} ({} -> {destination}): {e}", s.name))?,
                    );
                }
                for (local, (j, op)) in
                    indexed(s.routes, &format!("{path}.routes"), "endpoint", |op| {
                        &op.endpoint_name
                    })?
                {
                    let name = format!("{}.{local}", s.name);
                    check_protocol(op.protocol, Protocol::Http1, &format!("{path}.routes[{j}]"))?;
                    let (latency, measurement) =
                        timing_inputs(&name, op.local_work_ms, op.latency_ms)?;
                    routes.push(Route {
                        actor,
                        latency,
                        measurement,
                        name,
                        on_disconnect: op.on_disconnect,
                        exchange: Exchange::Http1 {
                            response_class: op.response_class,
                        },
                    });
                }
                Actor {
                    name: s.name,
                    replicas: s.replicas.get(),
                    workers: s.workers.get(),
                    queue: s.queue,
                    kind: ActorKind::Service,
                    connections,
                }
            }
            Declaration::Postgres(db) => {
                for (local, (j, op)) in indexed(
                    db.operations,
                    &format!("{path}.operations"),
                    "operation",
                    |op| &op.operation_name,
                )? {
                    let name = format!("{}.{local}", db.name);
                    check_protocol(
                        op.protocol,
                        Protocol::PostgresSimple,
                        &format!("{path}.operations[{j}]"),
                    )?;
                    let (latency, measurement) =
                        timing_inputs(&name, op.local_work_ms, op.latency_ms)?;
                    routes.push(Route {
                        actor,
                        latency,
                        measurement,
                        name,
                        on_disconnect: op.on_disconnect,
                        exchange: Exchange::PostgresSimple,
                    });
                }
                Actor {
                    name: db.name,
                    replicas: db.replicas.get(),
                    workers: db.workers.get(),
                    queue: db.queue,
                    connections: vec![],
                    kind: ActorKind::Postgres {
                        max_connections: in_range(
                            "max_connections",
                            db.max_connections.get(),
                            1,
                            1_000_000,
                        )?,
                    },
                }
            }
        };
        if start == routes.len() {
            return Err(format!(
                "{} needs at least one route or operation",
                compiled.name
            ));
        }
        in_range("workers", compiled.workers, 1, 1_000_000)?;
        in_range("queue.capacity", compiled.queue.capacity, 0, 1_000_000)?;
        in_range("replicas", compiled.replicas, 1, 100_000)?;
        actors.push(compiled);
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

fn timing_inputs(
    name: &str,
    local: Option<Latency>,
    measured: Option<timing::Measurement>,
) -> Result<(Distribution, Option<timing::Measurement>), String> {
    match (local, measured) {
        (Some(input), None) => Ok((
            input
                .compile(DAY)
                .map_err(|e| format!("{name}.local_work_ms: {e}"))?,
            None,
        )),
        // A calibration pass starts with no inferred overhead.
        (None, Some(profile)) => Ok((Latency::Fixed(0).compile(DAY)?, Some(profile))),
        _ => Err(format!(
            "{name}: specify exactly one of latency_ms and local_work_ms"
        )),
    }
}
