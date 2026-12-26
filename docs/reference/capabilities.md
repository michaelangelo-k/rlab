# What rlab can represent

Run `rlab capabilities --json` or `rlab capabilities --yaml` before translating a service configuration.
Look up values by type. For example, the `protocols` list contains the two
valid protocol IDs for receivers and their clients. DNS is a discovery option. To model HTTP/3
you would need capabilities beyond those listed here. Stop and report that
gap instead of silently assigning a different protocol.

The entries below are capability IDs. Some describe behavior such as
connection reuse. Only the fields in the [scene](../manual/scene.md),
[scenarios](../manual/scenarios.md) and [invariants](../manual/invariants.md) manuals are
YAML or JSON keys. The [actor reference](actors.md) explains who owns each resource.

| Type | Supported IDs |
| --- | --- |
| `backoff` | `fixed`, `linear`, `exponential` |
| `calibration` | `baseline`, `seeds`, `lead_percent`, `correlation`, `independent`, `aligned`, `staggered`, `boundary`, `handler`, `server`, `client`, `histogram`, `exponential`, `power`, `step`, `baseline_scene`, `trial` |
| `cancellation` | `cancel_ms`, `on_disconnect`, `cancel`, `continue` |
| `connection-pool` | `size`, `queue_capacity`, `discipline`, `acquire_timeout_ms`, `reuse`, `min_size`, `idle_timeout_ms`, `max_lifetime_ms`, `idle_eviction` |
| `database` | `replicas`, `workers`, `queue`, `operations`, `operation_name`, `protocol`, `latency_ms`, `local_work_ms`, `max_connections` |
| `deadlines` | `deadline_ms`, `timeout_ms`, `propagate_deadline` |
| `discovery` | `static`, `dns_ttl_ms` |
| `distributions` | `constant`, `discrete_percentiles`, `interpolation`, `linear`, `points`, `percentile`, `value`, `network_ms`, `latency_ms`, `local_work_ms` |
| `events` | `at`, `duration`, `target`, `unavailable_replicas`, `workers`, `extra_ms`, `latency_multiplier` |
| `execution` | `auto`, `reference`, `fanout` |
| `formats` | `yaml`, `json`, `ascii`, `mermaid`, `csv`, `vega-lite` |
| `http-response` | `response_class`, `2xx`, `3xx`, `4xx`, `5xx` |
| `idle-eviction` | `excess`, `all` |
| `interface` | `cli`, `stdio`, `json-rpc` |
| `invariants` | `database_connection_utilization`, `database_pools_fit_capacity`, `connection_pool_utilization`, `worker_utilization`, `queue_utilization`, `retry_budget_fits_deadline`, `connection_acquisition_fits_timeout`, `latency_below_timeout` |
| `jitter` | `none`, `full` |
| `journeys` | `entry`, `alias`, `calls`, `target`, `count`, `probability_ppm`, `id`, `after` |
| `model-input` | `actors`, `type`, `name`, `service`, `postgres` |
| `objective-fields` | `name`, `target`, `metric`, `percentile`, `window`, `min`, `max`, `min_samples` |
| `objectives` | `latency`, `success_rate`, `attempts`, `failures` |
| `protocols` | `http1`, `postgres_simple` |
| `queries` | `metadata`, `series`, `events`, `inspect`, `compare`, `results`, `inputs`, `report`, `graph` |
| `queues` | `fifo`, `lifo`, `capacity`, `reject_on_overflow` |
| `recording` | `off`, `metrics`, `replay`, `detailed`, `checkpoint_ms`, `bucket_ms`, `sqlite` |
| `replica-range` | `min`, `max`, `exhaustive`, `boundary`, `sampled`, `budget` |
| `retry` | `max_attempts`, `initial_delay_ms`, `max_delay_ms`, `backoff`, `jitter` |
| `routing` | `round_robin`, `random`, `least_loaded` |
| `service` | `replicas`, `workers`, `queue`, `routes`, `endpoint_name`, `protocol`, `latency_ms`, `local_work_ms`, `connections` |
| `session-reuse` | `lifo`, `fifo` |
| `workload` | `journey`, `rps`, `window`, `start`, `duration`, `seed` |
