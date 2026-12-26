# Reading a recording as a time series

At 15 search replicas in the [store experiment](../manual/cli.md#test-a-change),
the catalog reaches its limit at 1,014 ms. The first refusal comes one
millisecond later. These observations answer different questions. A full
database can keep serving requests on existing sessions. A new caller
fails only when it needs another session and the database cannot open it.

Use the `new.rlab` recording from the CLI example. Start with one-second
buckets. Then inspect just the interval around the first refusal.

```sh
rlab metrics --yaml
rlab series "$work/new.rlab" --metric database.open_connections --service catalog --json
rlab series "$work/new.rlab" --metric database.open_connections --service catalog --from 1012ms --to 1017ms --bucket 1ms
rlab events "$work/new.rlab" --kind connection_limit --target catalog.price --limit 3
```

The bucket from 1,000 through 1,999 ms has a minimum of 344, a maximum
of 400 and a mean of 399.58. It spends 986 ms at capacity. An average
alone would obscure the fact that the database filled up.

## Select series

Pass `--metric` and any relevant dimensions. Exact matches combine with
AND. An omitted dimension returns separate series for the matching
values. Use a qualified route such as `--route catalog.price`, a service
or database name such as `--service catalog` and a zero-based replica
number such as `--replica 0`. A pool belongs to its source replica, so
`--service search --replica 0 --destination catalog` identifies the pool
on the first search replica. `--protocol` accepts `http1` or
`postgres_simple`. The metric catalog lists the allowed dimensions for
each metric. An empty selection or unknown metric produces an error.

The query covers `[from,to)`, defaulting to the entire recording including
drain. Points are ordered by time then dimension values. The first bucket
starts at `from`. Each point includes `metric`, its labels, `start_ms`,
`end_ms` and `duration_ms`. The envelope includes `bucket_ms` and
`source`. A source of `recording` means whole stored buckets supplied
the data. A source of `replay` means the query split stored buckets and
recomputed the observations. rlab never interpolates. A query may return
at most 100,000 points across all series.

### What a point measures

| Kind | Fields and interpretation |
| --- | --- |
| Gauge | `min`, `max`, `sum`, `mean` and `last` across settled millisecond frames, plus `first_peak_ms`. The sum divided by duration gives the time-weighted mean. |
| Capacity | `capacity` is the common limit or null if absent or variable. `at_capacity_ms` counts settled frames at or above the applicable positive limit. `first_at_capacity_ms` is the first such frame in the bucket. `episodes` counts contiguous runs of full frames within the bucket. |
| Transition | `transition_peak` and `first_touch_ms` track grants to `pool.busy` and successful opens or assignments to `pool.open_connections` and `database.open_connections`. Null means no such observation. A lease granted and returned in one tick can touch capacity with zero settled milliseconds full. |
| Counter | `count` counts occurrences inside the bucket. |
| Rate | `count` and `rps`. A final 250 ms bucket with 100 completions contributes 400 completions per second. |
| Histogram | `histogram` maps integer milliseconds to counts. `count`, `p50`, `p90`, `p95`, `p99`, `p999` (99.9th percentile) and `max` describe this population. Percentiles use nearest rank. No samples gives null quantiles. |
| Ratio | `numerator` and `denominator` are summed before division. `ratio` is null for a zero denominator. |

When combining intervals, use a larger `--bucket`. Adding episode counts
double-counts a full interval spanning a boundary. Averaging p99 values
loses information about the underlying population. rlab joins the
boundary flags and merges the histograms before calculating those values.

### Simulation and checks

| Metric | Measurement |
| --- | --- |
| `simulation.requests` | External requests submitted. |
| `simulation.failed_requests` | Failed replies to external callers. A reply can fall in a later bucket than the submission. |
| `simulation.live_operations` | Operations still owned by the kernel, including queued and detached work. |
| `simulation.fanout` | First downstream attempts started across all levels divided by ingress starts. This is an interval ratio. Work started in an earlier bucket may still issue calls. |
| `invariant.violations` | Occurrences across all checks. Configuration violations belong to tick zero, runtime violations to the triggering tick, and a failed objective window to the later of its last tick and its last caller outcome. See `results` for identity and evidence. |

### Route outcomes

All route series identify the receiving `service`, `route` and `protocol`.
`route.rps` additionally distinguishes `status`. An attempt can fail while
waiting at the caller's pool, before the receiver sees it. A retry is
another attempt. External request counts and attempt counts usually differ.

| Metric | Measurement |
| --- | --- |
| `route.rps` | Caller-visible outcomes per second by status. |
| `route.started` | Attempt starts, including retries. |
| `route.latency_ms` | Time to a successful outcome, including waits and required downstream steps. Chart buckets use outcome time. User objectives group by start time. |
| `route.retries` | Extra attempts actually launched. |
| `route.amplification` | Attempt starts divided by first attempts for this route in this interval. |
| `route.backoff_ms` | Delays chosen when scheduling a retry. The caller can stop waiting before it launches. |
| `route.detached` | Calls that keep receiver work after the caller leaves. |
| `route.detached_ms` | How long that work continued, recorded at release. |

HTTP outcomes are `2xx`, `3xx`, `4xx` or `5xx` when a modeled HTTP
response exists. PostgreSQL uses `ok` or `connection_limit`. Both can
fail with `timeout`, `cancelled`, `downstream`, `unavailable`,
`queue_full`, `acquire_timeout` or `pool_full`. Those are simulator
outcomes. For example, a timeout does not imply a server emitted a 504.
`--status failed` combines unsuccessful outcomes, including cancellations.
A successful retry may hide an earlier failed attempt from its parent.
See the [protocol reference](protocols.md) for retry behavior.

### Replicas and databases

These series use `service` and `replica`. In particular, a busy worker
and an open database session are separate resources.

| Metric | Measurement |
| --- | --- |
| `replica.workers` | Concurrent worker limit, including temporary changes. |
| `replica.inflight` | Workers assigned to operations. Existing work can outlive a reduction in the limit. |
| `replica.queued` | Requests waiting for workers. |
| `replica.admitted` | Requests granted a worker. |
| `replica.available` | One if eligible for new traffic, zero during a modeled outage. |
| `database.open_connections` | All open sessions, including idle sessions retained by clients. |
| `database.refused` | Opens rejected at this replica's connection limit, including warm-up attempts. The sweep's application refusal count excludes warm-up. |

### Client pools

Each point specifies the owning `service` and `replica`, the
`destination` and `protocol`. Pool measurements include every route using
that connection.

| Metric | Measurement |
| --- | --- |
| `pool.open_connections` | Idle sessions plus leased connections at the end of each tick. |
| `pool.busy` | Outstanding leases, including leases retained by detached work. |
| `pool.idle` | Sessions available for reuse. |
| `pool.waiting` | Attempts waiting for a lease. |
| `pool.acquire_ms` | Time from attempt start to a permit grant. A subsequent connection open can fail. |
| `pool.opened` | New sessions successfully opened, including warm-up. |
| `pool.reused` | Leases filled by an idle session. |
| `pool.retired` | Sessions closed because of an idle or lifetime limit. |
| `pool.warm_failures` | Failed attempts to restore the minimum idle and busy session count. |

## Event rows

`events` accepts the same `--from` and `--to` bounds. Filter by
`--target SERVICE.ROUTE` and `--kind`. Failure kinds match the route
statuses above. Additional kinds are `retry`, `detached` and `released`
(the end of detached work). Detailed recordings also expose `start`
and the successful outcome kinds. `failed` is a series aggregation,
so use individual kinds for events.

Each row has `tick_ms`, `target`, `kind`, `count`, `operation` and `root`.
A normal recording groups identical kinds on the same route and tick.
Its IDs are those of the first matching operation. Detailed mode keeps
individual rows in execution order. Use `--limit` from 1 to 10,000
(default 1,000). Pass the returned `next_offset` as `--offset` on an
otherwise identical query until it becomes null.

For a failure in replay or detailed mode, use
[`request.inspect`](api.md#follow-a-failure) to follow the request
identified by the row. For example, a group of four connection refusals
supplies one operation ID. The returned trace follows that first refusal
and its caller. The other three refusals may belong to different callers.
Metrics-only mode lacks the checkpoints needed to reconstruct a request.

## Render outside the engine

`--format csv` returns a flat table. `--format vega-lite` emits a
self-contained chart specification with inline points. It plots gauge
maxima, p99 for histograms, rates, ratios or counts against the start
time, with a line for each label combination. For a different view,
use JSON or YAML and pick the statistic in the frontend. The engine
does not draw a chart or require a display.
