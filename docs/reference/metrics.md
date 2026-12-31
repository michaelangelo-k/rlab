# Reading a recording as a time series

Run `rlab metrics --json` to list names, types and units. In the
[timeout example](../examples/timeout.md), query the 200 ms disturbance and its
aftermath using the same recording.

```sh
rlab series proposed.rlab --metric simulation.failed_requests --bucket 10ms --from 390ms --to 630ms --format csv
rlab series proposed.rlab --metric route.latency_ms --route api.submit --bucket 10ms --json
rlab events proposed.rlab --target orders.write --kind timeout --limit 3 --json
```

Counts sum over the time range. Rates divide counts by the actual elapsed
duration, including the last partial bucket. For gauges, `transition_peak`
includes instantaneous changes. `mean` is occupancy area divided by duration.
Utilization divides the area by integrated capacity. A full connection pool
and a refusal are different observations. Latency percentiles describe
successful completions. Pair them with failures and timeouts.

Filter by `service`, `replica`, `destination`, `route` or `status` where
applicable. For two protocols connecting the same actors, retain the protocol
in the pool identity. `events.query` can restrict by `root`, `kind`, `target`,
`failures_only` and an interval. Page via `limit` and `next_offset`.
Use `request.inspect` to follow the selected `logical_operation` and `kind`
through its final release. The [recording contract](../architecture/recording.md)
explains how frames are reconstructed.

If some traffic could not be simulated, the response includes `scope.run_id`,
`scope.omitted_routes` (stable IDs) and `scope.omitted_names` (display names).
Totals cover the simulated traffic. Route metrics omit excluded routes.
Filtering to one of them returns an empty `points` array. A measured idle
route still has buckets with zero starts. Event queries carry the same
scope even when no events match.

On partial runs, CSV marks each measurement with `coverage=partial` and
lists the omitted names and run ID on the first row. If every matching
route was excluded, the CSV contains one `coverage=omitted` row without
measurements. Vega-Lite titles name the omitted routes.

## Recorded metrics

A zero-duration request raises `transition_peak` on both
`simulation.live_operations` and `replica.inflight`. Its contribution to
`mean`, `max` and `at_capacity_ms` is zero. `first_touch_ms` records a
capacity hit even when the grant is returned immediately.

| Metric | Kind | Unit | Labels |
|---|---|---|---|
| `simulation.live_operations` | gauge | operations | None |
| `simulation.requests` | counter | requests | None |
| `simulation.failed_requests` | counter | requests | None |
| `simulation.fanout` | ratio | initial operations per ingress | None |
| `invariant.violations` | counter | occurrences | None |
| `route.rps` | rate | outcomes/s | service, route, protocol, status |
| `route.started` | counter | attempts | service, route, protocol |
| `route.latency_ms` | histogram | ms | service, route, protocol |
| `route.retries` | counter | attempts | service, route, protocol |
| `route.amplification` | ratio | attempts per initial call | service, route, protocol |
| `route.backoff_ms` | histogram | ms | service, route, protocol |
| `route.detached` | counter | attempts | service, route, protocol |
| `route.detached_ms` | histogram | ms | service, route, protocol |
| `replica.inflight` | gauge | workers | service, replica |
| `replica.workers` | gauge | workers | service, replica |
| `replica.queued` | gauge | requests | service, replica |
| `replica.admitted` | counter | requests | service, replica |
| `replica.available` | gauge | boolean | service, replica |
| `database.open_connections` | gauge | sessions | service, replica |
| `database.refused` | counter | sessions | service, replica |
| `pool.open_connections` | gauge | sessions | service, replica, destination, protocol |
| `pool.busy` | gauge | leases | service, replica, destination, protocol |
| `pool.idle` | gauge | sessions | service, replica, destination, protocol |
| `pool.waiting` | gauge | requests | service, replica, destination, protocol |
| `pool.acquire_ms` | histogram | ms | service, replica, destination, protocol |
| `pool.opened` | counter | sessions | service, replica, destination, protocol |
| `pool.reused` | counter | sessions | service, replica, destination, protocol |
| `pool.retired` | counter | sessions | service, replica, destination, protocol |
| `pool.warm_failures` | counter | opens | service, replica, destination, protocol |
