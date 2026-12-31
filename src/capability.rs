//! Stable machine-readable IDs. The manual and base rules are checked against
//! the public CLI in the repository gate. Names here do not enable a protocol.
pub const CATALOG: &[(&str, &[&str])] = &[
    (
        "model-input",
        &[
            "actors",
            "id",
            "name",
            "routes",
            "operations",
            "connections",
        ],
    ),
    ("protocols", &["http1", "postgres_simple"]),
    (
        "paired",
        &[
            "baseline_scene",
            "headroom",
            "matched_requests",
            "new_failures",
            "recoveries",
            "replay",
            "identical",
            "evidence",
        ],
    ),
    ("execution", &["steady", "random", "bursty"]),
    ("discovery", &["static", "dns_ttl_ms"]),
    (
        "service",
        &[
            "id",
            "replicas",
            "workers",
            "queue",
            "routes",
            "endpoint_name",
            "protocol",
            "latency_ms",
            "connections",
        ],
    ),
    (
        "database",
        &[
            "id",
            "replicas",
            "workers",
            "queue",
            "operations",
            "operation_name",
            "protocol",
            "latency_ms",
            "max_connections",
        ],
    ),
    (
        "connection-pool",
        &[
            "size",
            "queue_capacity",
            "discipline",
            "acquire_timeout_ms",
            "reuse",
            "min_size",
            "idle_timeout_ms",
            "max_lifetime_ms",
            "idle_eviction",
        ],
    ),
    (
        "routing",
        &["round_robin", "random", "least_outstanding_requests"],
    ),
    (
        "cancellation",
        &["cancel_ms", "on_disconnect", "cancel", "continue"],
    ),
    ("idle-eviction", &["excess", "all"]),
    ("session-reuse", &["lifo", "fifo"]),
    (
        "queues",
        &["fifo", "lifo", "capacity", "reject_on_overflow"],
    ),
    ("deadlines", &["timeout_ms", "propagate_deadline"]),
    (
        "retry",
        &[
            "max_attempts",
            "initial_delay_ms",
            "max_delay_ms",
            "backoff",
            "jitter",
        ],
    ),
    ("backoff", &["fixed", "linear", "exponential"]),
    ("jitter", &["none", "full"]),
    (
        "distributions",
        &[
            "constant",
            "discrete_percentiles",
            "points",
            "percentile",
            "value",
            "network_ms",
            "latency_ms",
        ],
    ),
    (
        "calibration",
        &["latency_ms", "percentiles", "baseline_scene", "run_id"],
    ),
    (
        "journeys",
        &[
            "entry",
            "alias",
            "calls",
            "target",
            "count",
            "probability_ppm",
            "id",
            "after",
        ],
    ),
    (
        "workload",
        &[
            "id",
            "journey",
            "rps",
            "window",
            "start",
            "duration",
            "timeout_ms",
        ],
    ),
    (
        "events",
        &[
            "at",
            "duration",
            "target",
            "unavailable_replicas",
            "workers",
            "extra_ms",
            "latency_multiplier",
        ],
    ),
    (
        "invariants",
        &[
            "database_connection_utilization",
            "database_pools_fit_capacity",
            "connection_pool_utilization",
            "worker_utilization",
            "queue_utilization",
            "retry_budget_fits_deadline",
            "connection_acquisition_fits_timeout",
            "latency_below_timeout",
        ],
    ),
    (
        "objectives",
        &["latency", "success_rate", "attempts", "failures"],
    ),
    (
        "objective-fields",
        &[
            "name",
            "target",
            "metric",
            "percentile",
            "window",
            "min",
            "max",
            "min_samples",
        ],
    ),
    (
        "replica-range",
        &["min", "max", "exhaustive", "boundary", "sampled", "budget"],
    ),
    (
        "http-response",
        &["response_class", "2xx", "3xx", "4xx", "5xx"],
    ),
    (
        "recording",
        &[
            "replay",
            "request_trace",
            "checkpoint_ms",
            "bucket_ms",
            "sqlite",
        ],
    ),
    (
        "queries",
        &[
            "metadata", "series", "events", "inspect", "compare", "results", "inputs", "report",
            "graph",
        ],
    ),
    (
        "formats",
        &["yaml", "json", "ascii", "mermaid", "csv", "vega-lite"],
    ),
    ("interface", &["cli", "stdio", "json-rpc"]),
];

// Drafts can contain partial records. This projection supplies the field layout
// and scalar wire types to every editor. Input compilation remains the authority
// for values, paths, references, conditional requirements and combinations.
use serde::Serialize;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Text,
    Integer,
    Decimal,
    Boolean,
    List,
    Object,
    Strings,
    Percentiles,
    CountOrDuration,
    Rate,
    Delay,
    Range,
}

#[derive(Serialize)]
pub(crate) struct Field {
    key: &'static str,
    label: &'static str,
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    default: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    condition: Option<&'static str>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    choices: &'static [&'static str],
    advanced: bool,
}
impl Field {
    fn optional(mut self, default: &'static str) -> Self {
        self.default = Some(default);
        self
    }
    fn when(mut self, condition: &'static str) -> Self {
        self.condition = Some(condition);
        self
    }
    fn choices(mut self, values: &'static [&'static str]) -> Self {
        self.choices = values;
        self
    }
    fn advanced(mut self) -> Self {
        self.advanced = true;
        self
    }
}
fn field(key: &'static str, label: &'static str, kind: Kind) -> Field {
    Field {
        key,
        label,
        kind,
        choices: &[],
        default: None,
        condition: None,
        advanced: false,
    }
}

pub(crate) fn schema() -> std::collections::BTreeMap<&'static str, Vec<Field>> {
    use Kind::*;
    let id = || field("id", "Stable ID", Text).advanced();
    let protocol = |certain| field("protocol", "Protocol", Text).choices(certain);
    let latency = || field("latency_ms", "Response latency (ms)", Percentiles);
    let disconnect = || {
        field("on_disconnect", "On disconnect", Text)
            .choices(&["cancel", "continue"])
            .optional("cancel")
            .advanced()
    };
    let discipline = || {
        field("discipline", "Waiting order", Text)
            .choices(&["fifo", "lifo"])
            .optional("fifo")
    };
    let stream = || field("duration", "Duration", Text);
    let target = || field("target", "Destination", Text);
    let name = || field("name", "Name", Text);
    let points = || field("points", "Percentile points", List);
    let labels = |group| CATALOG.iter().find(|(k, _)| *k == group).unwrap().1;
    [
        ("scene", vec![field("actors", "Actors", List)]),
        ("scenarios", vec![field("scenarios", "Scenarios", List)]),
        ("invariants", vec![field("invariants", "Invariants", List)]),
        (
            "actors",
            vec![
                name(),
                id(),
                field("workers", "Workers per replica", Integer),
                field("replicas", "Replicas", Range).optional("1"),
                field("routes", "HTTP routes", List).optional("None"),
                field("operations", "PostgreSQL operations", List).optional("None"),
                field(
                    "max_connections",
                    "PostgreSQL sessions per replica",
                    Integer,
                )
                .when("operations"),
                field("connections", "Connections", List).optional("None"),
                field("queue", "Worker queue", Object).optional("Reject when busy"),
            ],
        ),
        (
            "replicas",
            vec![
                field("min", "Minimum replicas", Integer),
                field("max", "Maximum replicas", Integer),
            ],
        ),
        (
            "queue",
            vec![field("capacity", "Waiting places", Integer), discipline()],
        ),
        (
            "routes",
            vec![
                field("endpoint_name", "Route name", Text),
                id(),
                protocol(&["http1"]),
                latency(),
                field("response_class", "Response class", Text)
                    .choices(&["2xx", "3xx", "4xx", "5xx"])
                    .optional("2xx"),
                disconnect(),
            ],
        ),
        (
            "operations",
            vec![
                field("operation_name", "Operation name", Text),
                id(),
                protocol(&["postgres_simple"]),
                latency(),
                disconnect(),
            ],
        ),
        (
            "connections",
            vec![
                target(),
                protocol(labels("protocols")),
                field("timeout_ms", "Timeout (ms)", Decimal),
                field("pool", "Connection pool", Object),
                field("retry", "Retries", Object).optional("One attempt"),
                field("balance", "Load balancing", Text)
                    .choices(labels("routing"))
                    .optional("round_robin"),
                field("network_ms", "Network delay (ms)", Delay).optional("0"),
                field("dns_ttl_ms", "DNS cache (ms)", Decimal)
                    .optional("Live endpoints")
                    .advanced(),
                field("propagate_deadline", "Forward timeout", Boolean)
                    .choices(&["true", "false"])
                    .optional("false")
                    .advanced(),
                field("cancel_ms", "Cancellation delay (ms)", Decimal)
                    .optional("0")
                    .advanced(),
            ],
        ),
        (
            "pool",
            vec![
                field("size", "Maximum sessions", Integer),
                field("min_size", "Minimum sessions", Integer).optional("0"),
                field("queue_capacity", "Waiting places", Integer).optional("0"),
                discipline(),
                field("acquire_timeout_ms", "Acquisition timeout (ms)", Decimal)
                    .optional("Connection timeout"),
                field("reuse", "Reuse order", Text)
                    .choices(labels("session-reuse"))
                    .optional("lifo")
                    .advanced(),
                field("idle_timeout_ms", "Idle timeout (ms)", Decimal)
                    .optional("Unlimited")
                    .advanced(),
                field("idle_eviction", "Evict idle sessions", Text)
                    .choices(labels("idle-eviction"))
                    .optional("excess")
                    .when("idle_timeout_ms")
                    .advanced(),
                field("max_lifetime_ms", "Maximum lifetime (ms)", Decimal)
                    .optional("Unlimited")
                    .advanced(),
            ],
        ),
        (
            "retry",
            vec![
                field("max_attempts", "Maximum attempts", Integer).optional("1"),
                field("backoff", "Backoff", Text)
                    .choices(labels("backoff"))
                    .optional("fixed"),
                field("initial_delay_ms", "Initial delay (ms)", Decimal).optional("0"),
                field("max_delay_ms", "Maximum delay (ms)", Decimal).optional("60000"),
                field("jitter", "Jitter", Text)
                    .choices(labels("jitter"))
                    .optional("none"),
            ],
        ),
        ("network_ms", vec![points()]),
        (
            "rps",
            vec![field("window", "Sampling window", Text), points()],
        ),
        (
            "points",
            vec![
                field("percentile", "Percentile", Text),
                field("value", "Value", Decimal),
            ],
        ),
        (
            "scenario",
            vec![
                name(),
                stream(),
                field("workload", "Traffic streams", List),
                field("journeys", "Journeys", List).optional("None"),
                field("events", "Events", List).optional("None"),
            ],
        ),
        (
            "workload",
            vec![
                field("journey", "Route or alias", Text),
                id(),
                field("rps", "Requests per second", Rate),
                field("start", "Start", Text).optional("0ms"),
                stream().optional("Until scenario ends"),
                field("timeout_ms", "Timeout (ms)", Decimal).optional("No timeout"),
            ],
        ),
        (
            "journeys",
            vec![
                field("entry", "Entry route", Text),
                field("alias", "Alias", Text).optional("Use the route name"),
                field("calls", "Downstream calls", List).optional("None"),
            ],
        ),
        (
            "calls",
            vec![
                field("target", "Call destination", Text),
                field("count", "Copies per request", Integer).optional("1"),
                id(),
                field("after", "Wait for success", Strings).optional("No prerequisites"),
                field("probability_ppm", "Probability (ppm)", Integer).optional("1000000"),
            ],
        ),
        (
            "events",
            vec![
                field("target", "Actor", Text),
                field("at", "Start", Text),
                stream(),
                field("extra_ms", "Additional latency (ms)", Decimal).when("effect"),
                field("workers", "Workers per replica", Integer).when("effect"),
                field("unavailable_replicas", "Unavailable replicas", Integer).when("effect"),
                field("latency_multiplier", "Latency multiplier", Integer).when("effect"),
            ],
        ),
        (
            "objective",
            vec![
                name(),
                field("target", "Route or operation", Text),
                field("metric", "Metric", Text).choices(labels("objectives")),
                field("percentile", "Successful latency percentile", Decimal).when("latency"),
                field("min", "Minimum success rate", Text).when("success_rate"),
                field("max", "Maximum", CountOrDuration).when("latency|attempts|failures"),
                field("window", "Observation window", Text),
                field("min_samples", "Minimum samples", Integer).optional("1"),
            ],
        ),
    ]
    .into()
}
