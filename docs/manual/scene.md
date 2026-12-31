# Describe the infrastructure in `scene.yaml`

A service can have hundreds of callers and still have just one implementation
of a route. Define the route once in the scene. The
[scenario](scenarios.md) says which requests reach it and how much work
those requests create downstream.

Here, four API replicas each have up to 32 connections to one PostgreSQL
instance. The API can open as many as 128 connections in total. The database
accepts up to 160 and can execute 128 queries at once. A connection can remain open after its query returns.

```yaml
actors:
  - id: api
    name: api
    replicas: 4
    workers: 32
    queue: { capacity: 64, discipline: fifo }
    routes:
      - {id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 100
        pool:
          size: 32
          queue_capacity: 24
          acquire_timeout_ms: 20
        retry:
          max_attempts: 2
          backoff: fixed
          initial_delay_ms: 5
  - id: data
    name: data
    workers: 128
    max_connections: 160
    queue: { capacity: 16 }
    operations:
      - id: read
        operation_name: read
        protocol: postgres_simple
        latency_ms: {p0: 1, p100: 1}
```

Pair this file with the first example in [scenarios.md](scenarios.md).
Use `invariants: []` in the third file to run just the built-in checks.

## File conventions

Each UTF-8 input file has one YAML or JSON document, at most 4 MiB. Use string keys and
omit optional fields to request defaults. Duplicate keys, unknown fields,
explicit nulls and custom tags are invalid. Names for actors, routes,
operations, scenarios and journey aliases are case-sensitive. Use 1–96 ASCII
letters, digits, hyphens or underscores. The period in `api.get` separates
the actor name from its route. Actor names are unique across services and
databases. Route names need be unique only within their actor.

Give each actor, route and operation a permanent string `id`. Use the same
characters and length limits as names. An ID can start out equal to the name.
If you rename the `api` service to `web`, keep `id: api` and update references
such as `api.get` to `web.get`. RLab uses IDs to match work across runs and
names to resolve references and label results. Reordering entries preserves
those identities.

Fields ending in `_ms` take decimal milliseconds. Their upper bound is
86,400,000 (one day). Values must represent a whole number of picoseconds.
Decimal exponents are accepted, so `1e-9` ms equals one picosecond.
Values of zero are allowed where indicated below.

## Composing capabilities

An actor can declare HTTP routes, PostgreSQL operations or both. Each
replica shares a worker pool and admission queue across those capabilities.
It may also own independent client pools, one per destination and protocol.
Inbound capacity and outbound outstanding requests have different owners.
A route or operation name and ID must be unique within that actor.

| Property | Values and default | Meaning |
| --- | --- | --- |
| `id` | Required on every actor, unique in the scene | Stable identity of the service or database. |
| `name` | Required on every actor, unique in the scene | Used in connection targets, qualified names and reports. |
| `replicas` | Integer 1–100,000, default 1, or `{min: 2, max: 12}` | A fixed count of independent instances, or an inclusive range of counts to test in separate runs. Both endpoints are required and `1 ≤ min ≤ max ≤ 100000`. |
| `workers` | Required, 1–1,000,000 | Maximum active requests or queries. A request holding a worker keeps it while it waits on dependencies. |
| `queue` | Optional object | Admission queue when all workers are occupied. |
| `queue.capacity` | Required when specifying a queue, 0–1,000,000 | Additional waiting requests. Omitting the queue gives zero waiting places. |
| `queue.discipline` | `fifo` (default), `lifo` | Serve the oldest or newest waiter first. New requests are rejected if there is no room. |
| `routes` | HTTP server capability | Each entry describes a service operation such as `get`. |
| `routes[].id`, `operations[].id` | Required on each route or operation, unique within its actor | Two services may both have a route with `id: get`. |
| `endpoint_name` | Required on each route, unique within the service | The local part of a route name. For `api.get` use `get`. |
| `operations` | PostgreSQL server capability | Each entry describes a query class such as `read`. Database operations terminate a call path. |
| `operation_name` | Required on each operation, unique within the database | The local part of an operation name. For `data.read` use `read`. |
| `protocol` | Required on every route (`http1`) and operation (`postgres_simple`) | Specifies the protocol the receiver accepts, including for direct ingress. |
| `latency_ms` | Required nonempty [percentile map](#distributions) | Full time from arrival at the receiver to its reply, including queueing and joined calls. |
| `response_class` | Optional on service routes only, `2xx` (default), `3xx`, `4xx`, `5xx` | Response sent after successful work. A 3xx counts as success. A 4xx suppresses a retry on that hop. A 5xx allows retries. See [HTTP outcomes](../reference/protocols.md). |
| `on_disconnect` | Per route or operation, `cancel` (default) or `continue` | Stop at cancellation delivery or keep processing until the work ends. A deadline explicitly sent to this receiver still applies. |
| `max_connections` | Required exactly when declaring operations, 1–1,000,000 | Limit on open client sessions, including idle sessions. |
| `connections` | Optional list, empty by default | Each replica shares a client policy and pool across calls to the same destination and protocol. A second protocol has its own pool. |

Across the scene there can be up to 4,096 routes and operations, 100,000
replicas and 100,000 outbound pools. A service with 12 replicas and three
destinations creates 36 pools. The sum of all pool minimums after expanding
replicas must be at most 1,000,000.

For example, replace `replicas: 4` above with `replicas: {min: 4, max: 8}`.
At eight API replicas the pools can open 256 connections in total against
a database limit of 160. How many actually open depends on traffic, query
duration and idle reuse. Use [exploration](exploration.md) to test each count
or select one with `--replicas api=8`. The count stays fixed for that run.

## Outbound connections

Each entry in `connections` names the destination actor. The scenario
selects a route or operation on that destination. A positive pool minimum opens sessions
even when the scenario sends no requests to this destination.

| Property | Values and default | Meaning |
| --- | --- | --- |
| `target` | Unique together with protocol | For calls to `data.read`, use `data`. |
| `protocol` | Required, `http1` for a route or `postgres_simple` for an operation | Must match the receiver's [protocol](../reference/protocols.md). rlab checks even unused connections. |
| `timeout_ms` | Required, positive | Deadline per attempt, starting before pool acquisition. Includes network delay, remote waiting and processing. A reply at the deadline is late. |
| `propagate_deadline` | Boolean, default `false` | Send the attempt deadline to the receiver. If the calling service received a deadline, use the earlier of that deadline and the new attempt timeout. |
| `cancel_ms` | Milliseconds, default 0 | Time from caller abandonment to cancellation delivery for work already queued or running at the destination. Independent of `network_ms`. See [cancellation](../reference/protocols.md). |
| `network_ms` | Default 0, fixed or distribution | Outbound transit after admission to the pool. The reply adds no transit time. |
| `balance` | `round_robin` (default), `random`, `least_outstanding_requests` | The least outstanding policy compares this caller’s active requests to each endpoint on dispatch. Counts change immediately, including on reuse. A pinned connection keeps its endpoint. |
| `dns_ttl_ms` | Optional, zero allowed | Cache the eligible endpoints for this many milliseconds. Zero refreshes on every lookup. Omitting this field uses the live endpoint list. |
| `pool` | Required object | Bound the number of sessions this replica can open to the destination. |
| `pool.size` | Required, 1–1,000,000 | Includes leased and idle sessions. Each session carries at most one active operation. |
| `pool.min_size` | 0 through `size`, default 0 | Target number of open sessions per source replica, including busy sessions. The pool first tries to reach this target at time zero. |
| `pool.idle_timeout_ms` | Positive, omitted for unlimited idle time | Time since the last return to the pool. Reuse starts a new idle period on return. |
| `pool.idle_eviction` | `excess` (default) or `all`, requires `idle_timeout_ms` | Retire the oldest eligible idle sessions down to the minimum, or retire every expired idle session and then replenish the minimum. |
| `pool.max_lifetime_ms` | Positive, omitted for unlimited age | Age from initial open. A session in use at that age closes on return. |
| `pool.reuse` | `lifo` (default) or `fifo` | Pick the most recently returned or longest idle session. This controls which pinned endpoint is reused. |
| `pool.queue_capacity` | 0–1,000,000, default 0 | Maximum waiters for a connection. With no room to wait, a call fails immediately. |
| `pool.discipline` | `fifo` (default), `lifo` | Order of waiting attempts when a connection becomes available. |
| `pool.acquire_timeout_ms` | Positive, defaults to `timeout_ms` | Maximum time in the pool queue. The attempt deadline continues to run. |
| `retry` | Optional object | Additional attempts after failure. The default is one attempt in total. |
| `retry.max_attempts` | 1–32, default 1 | Total attempts, including the first. |
| `retry.backoff` | `fixed` (default), `linear`, `exponential` | Determines delay between attempts. See below. |
| `retry.initial_delay_ms` | Default 0, at most `max_delay_ms` | Delay before the first retry, before any jitter. |
| `retry.max_delay_ms` | Default 60,000, zero allowed | Upper bound on each backoff. |
| `retry.jitter` | `none` (default), `full` | Full jitter samples an integer from zero through the capped delay, inclusive. |

With a 5 ms initial delay, the first three retry delays are 5, 5, 5 ms
for fixed backoff, 5, 10, 15 ms for linear, and 5, 10, 20 ms for
exponential. The cap applies before jitter. The static budget check uses
the largest permitted delay. For the API above, two 100 ms attempts with a
5 ms delay can occupy 205 ms of its caller's budget. A retry requires an
active parent and a failed attempt.

## Distributions

For response times use named percentiles, for example
`latency_ms: {p50: 4, p89: 8.75, p99.99: 40}`. A single rank is valid.
Use `{p0: 4, p100: 4}` for a known fixed duration. Values must be
nondecreasing by rank. Ranks run from p0 to p100 with up to ten fractional
digits. Equivalent spellings such as p89 and p89.0 collide. The measurement
includes the receiver's wait for workers and joined calls. Exclude the
requester's pool wait and its outbound transit. RLab infers processing
schedules and tests them against the original deployment. See
[calibration](../architecture/calibration.md).

For outbound transit use a constant or cumulative steps such as
`network_ms: {points: [{percentile: p90, value: 0.3}, {percentile: p100, value: 1}]}`.
The step function must cover the entire range. A workload rate uses the
same step form with an extra window. These describe direct simulation
inputs for transit and demand, separate from receiver measurements.
