# Describe the infrastructure in `scene.yaml`

A service can have hundreds of callers and still have just one implementation
of a route. Define the route once in the scene. The
[scenario](scenarios.md) says which requests reach it and how much work
those requests create downstream.

Here, four API replicas each have up to eight connections to one PostgreSQL
instance. The API can open as many as 32 connections in total. The database
accepts up to 40 and can execute 16 queries at once. If all 32 connections
issue a query together, 16 can run and the others have room in the database
queue. A connection can remain open after its query returns.

```yaml
actors:
  - type: service
    name: api
    replicas: 4
    workers: 32
    queue: { capacity: 64, discipline: fifo }
    routes:
      - {endpoint_name: get, protocol: http1, local_work_ms: 2}
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 100
        pool:
          size: 8
          queue_capacity: 24
          acquire_timeout_ms: 20
        retry:
          max_attempts: 2
          backoff: fixed
          initial_delay_ms: 5
  - type: postgres
    name: data
    workers: 16
    max_connections: 40
    queue: { capacity: 16 }
    operations:
      - operation_name: read
        protocol: postgres_simple
        local_work_ms:
          points:
            - {percentile: p99, value: 5}
            - {percentile: p100, value: 25}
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

Fields ending in `_ms` take integer milliseconds. Their upper bound is
86,400,000 (one day). Values of zero are allowed where indicated below.

## Services and databases

The `actors` list must include at least one service. Each entry describes
identically configured replicas. Limits in the table apply **per replica**.
In this example, `api.get` receives HTTP/1 requests. The API then acts
as a PostgreSQL client when it calls `data.read`. Declaring both protocols
lets rlab check each connection against the receiving end before a run.

| Property | Values and default | Meaning |
| --- | --- | --- |
| `type` | Required on every actor, `service` or `postgres` | Determines whether the actor accepts service routes or database operations. |
| `name` | Required on every actor, unique in the scene | Used in connection targets, qualified names and reports. |
| `replicas` | Integer 1–100,000, default 1, or `{min: 2, max: 12}` | A fixed count of independent instances, or an inclusive range of counts to test in separate runs. Both endpoints are required and `1 ≤ min ≤ max ≤ 100000`. |
| `workers` | Required, 1–1,000,000 | Maximum active requests or queries. A request holding a worker keeps it while it waits on dependencies. |
| `queue` | Optional object | Admission queue when all workers are occupied. |
| `queue.capacity` | Required when specifying a queue, 0–1,000,000 | Additional waiting requests. Omitting the queue gives zero waiting places. |
| `queue.discipline` | `fifo` (default), `lifo` | Serve the oldest or newest waiter first. New requests are rejected if there is no room. |
| `routes` | Required nonempty list for services | Each entry describes a service operation such as `get`. |
| `endpoint_name` | Required on each route, unique within the service | The local part of a route name. For `api.get` use `get`. |
| `operations` | Required nonempty list for databases | Each entry describes a query class such as `read`. Database operations terminate a call path. |
| `operation_name` | Required on each operation, unique within the database | The local part of an operation name. For `data.read` use `read`. |
| `protocol` | Required on every route (`http1`) and operation (`postgres_simple`) | Specifies the protocol the receiver accepts, including for direct ingress. |
| `latency_ms` | Measured response time, as a scalar or [distribution](#distributions) | Includes time spent waiting for dependencies. Pair the measurement with the corresponding caller timeout. Supply exactly one of `latency_ms` and `local_work_ms` per route or operation. |
| `local_work_ms` | Known processing time, 0–86,400,000 or a [distribution](#distributions) | Elapsed local work starting at worker admission. The model lets this work overlap with independent downstream calls. |
| `response_class` | Optional on service routes only, `2xx` (default), `3xx`, `4xx`, `5xx` | Response sent after successful work. A 3xx counts as success. A 4xx suppresses a retry on that hop. A 5xx allows retries. See [HTTP outcomes](../reference/protocols.md#what-an-http-caller-receives). |
| `on_disconnect` | Per route or operation, `cancel` (default) or `continue` | Stop at cancellation delivery or keep processing until the work ends. A deadline explicitly sent to this receiver still applies. |
| `max_connections` | Required on each database, 1–1,000,000 | Limit on open client sessions, including idle sessions. |
| `connections` | Optional list on a service, empty by default | One outbound client policy per destination actor, shared by all routes on the source service. Each source replica has its own pool per destination. |

Across the scene there can be up to 4,096 routes and operations, 100,000
replicas and 100,000 outbound pools. A service with 12 replicas and three
destinations creates 36 pools. The sum of all pool minimums after expanding
replicas must be at most 1,000,000.

For example, replace `replicas: 4` above with `replicas: {min: 4, max: 8}`.
At eight API replicas the pools can open 64 connections in total against
a database limit of 40. How many actually open depends on traffic, query
duration and idle reuse. Use [exploration](exploration.md) to test each count
or select one with `--replicas api=8`. The count stays fixed for that run.

## Outbound connections

Each entry in `connections` names the destination actor. The scenario
selects a route or operation on that destination. A positive pool minimum opens sessions
even when the scenario sends no requests to this destination.

| Property | Values and default | Meaning |
| --- | --- | --- |
| `target` | Required actor name, unique within this list | For calls to `data.read`, use `data`. |
| `protocol` | Required, `http1` for a service or `postgres_simple` for a database | Must match the receiver's [protocol](../reference/protocols.md). rlab checks even unused connections. |
| `timeout_ms` | Required, positive | Deadline per attempt, starting before pool acquisition. Includes network delay, remote waiting and processing. A reply at the deadline is late. |
| `propagate_deadline` | Boolean, default `false` | Send the attempt deadline to the receiver. If the calling service received a deadline, use the earlier of that deadline and the new attempt timeout. |
| `cancel_ms` | Integer, default 0 | Time from caller abandonment to cancellation delivery for work already queued or running at the destination. Independent of `network_ms`. See [cancellation](../reference/protocols.md#when-a-caller-stops-waiting). |
| `network_ms` | Default 0, fixed or distribution | Outbound transit after admission to the pool. The reply adds no transit time. |
| `balance` | `round_robin` (default), `random`, `least_loaded` | Choose an endpoint when opening a session. Reusing an idle session keeps its destination. |
| `dns_ttl_ms` | Optional, zero allowed | Cache the eligible endpoints for this many milliseconds. Zero refreshes on every lookup. Omitting this field uses the live endpoint list. |
| `pool` | Required object | Bound the number of sessions this replica can open to the destination. |
| `pool.size` | Required, 1–1,000,000 | Includes leased and idle sessions. Each session carries at most one active operation. |
| `pool.min_size` | 0 through `size`, default 0 | Target number of open sessions per source replica, including busy sessions. The pool first tries to reach this target at tick zero. |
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

### Measured response times

Use `latency_ms` when you have observations of the total time to serve a
request. Choose the point at which the timer starts. An incoming request
can wait for a worker before the handler even sees it. A measurement
taken at the handler excludes that wait. A server measurement includes
it. A client measurement also includes time spent acquiring an outbound
connection and reaching the server.

| `boundary` | Timer starts | Timer ends |
| --- | --- | --- |
| `server` (default) | Request reaches the destination | Response |
| `handler` | A worker admits the request | Response |
| `client` | Caller starts the attempt | Response |

All three measurements include downstream work. Set the applicable
`timeout_ms` on the calling connection or `deadline_ms` on the workload
for direct ingress. The timeout bounds the caller's wait. It does not
measure the time a disconnected receiver needs to finish.

For example, a service with a 100 ms caller deadline reports three
percentiles for a route. The p50 means that at least half the measured
responses took 10 ms or less. It says nothing about how many took
exactly 10 ms.

```yaml
latency_ms: {p50: 10, p90: 15, p99: 50}
```

The same points can be supplied as a list, with an explicit boundary and
a choice of how to fill the gaps between measurements.

```yaml
latency_ms:
  boundary: server
  interpolation: exponential
  points:
    - {percentile: p50, value: 10}
    - {percentile: p90, value: 15}
    - {percentile: p99, value: 50}
```

Use the default `exponential` curve or compare it with `power`, `linear`
and `step`. The [curve definitions](../architecture/curves.md) explain
how each maps a sampled rank to milliseconds. The caller timeout supplies
the upper bound when you omit p100. Timeout expiry wins a tie with a
response. A fixed observation can be written as `latency_ms: 10`.

If you measured how many requests finished in each millisecond, you
can supply the actual counts. Each count belongs to that duration alone.
Convert cumulative bucket counts before using this format. If the
buckets group many durations together, their upper limits alone cannot
recover the durations within the buckets.

```yaml
latency_ms:
  boundary: handler
  histogram:
    - {value: 20, count: 40}
    - {value: 50, count: 10}
```

Use distinct durations with positive counts. The histogram already
specifies the distribution, so omit `interpolation`.

The simulator [calibrates](../architecture/calibration.md) local work
against those measurements and the [call ordering](scenarios.md#outbound-calls).
For instance, a route that returns in 100 ms and awaits a 90 ms query
could do 10 ms of work before sending the query or overlap its work
with the query. A slower database can affect those two implementations
differently. Inspect the fit and the assumptions that change the verdict
before acting on the result.

### Explicit local work, network delay and traffic

Use `local_work_ms` for known or synthetic work on a worker. For example,
the opening model gives the API 2 ms of work and each database read
5 or 25 ms. If both reads take 5 ms, begin immediately and can run
concurrently, the route returns after 5 ms. If the second read must
wait for the first, the route returns after 10 ms.

Supply a fixed integer or a `points` list. The discrete sampler draws
one rank and returns the first value whose percentile covers it. The
database example assigns 5 ms to 99% of draws and 25 ms to the remaining
1%. The same discrete sampler handles `network_ms` and [variable
RPS](scenarios.md#workload-streams).

For discrete points, use percentile labels from `p0.0001` through `p100`
with at most four fractional digits. Include `p100`, make the values
nondecreasing and specify each percentile once. Two spellings such as
`p99.2` and `p99.20` identify the same rank.

For explicit local work you can also set `interpolation: linear` with
both `p0` and `p100` supplied. This interpolates between adjacent values
and rounds durations up to integer milliseconds.
