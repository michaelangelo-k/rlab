# Drive the system with scenarios.yaml

In the [scene](scene.md), four API replicas share a database. This
scenario sends 1,000 requests per second, each requiring two reads.
In the first Steady run, that means 10,000 requests and 20,000 reads.

```yaml
scenarios:
  - name: browse
    duration: 10s
    workload:
      - {id: browse, journey: load_page, rps: 1000, timeout_ms: 500}
    journeys:
      - entry: api.get
        alias: load_page
        calls:
          - {id: read, target: data.read, count: 2}
```

Give each scenario a unique `name` and positive `duration` up to 24 h.
Write durations as a decimal with `ps`, `ns`, `us`, `µs`, `ms`, `s`, `m` or `h`.
Times must resolve to whole picoseconds. Windows include the start and
exclude the end. New demand stops at the end and outstanding work drains.

## Workload streams

Every stream needs a distinct stable `id`, a `journey` (route or alias) and
`rps`. Its optional `start` defaults to zero. Its `duration` defaults to the
remaining scenario time. `timeout_ms` sets how long the external client
waits. Omitting it leaves the external client waiting for the result.
External clients issue one request. A downstream connection may retry it.

Use an integer rate up to 1,000,000 per stream. To model a varying rate use
`rps: {window: 100ms, points: [{percentile: p50, value: 50}, {percentile: p100, value: 100}]}`.
RLab selects a rate in each interval and preserves fractional demand between
intervals. A rate distribution needs a highest point at p100 and positive peak.

RLab applies the built-in [traffic patterns](../architecture/paired-execution.md)
automatically. Steady varies phase. Random varies spacing independently.
Bursty concentrates demand. The same incoming requests reach both deployments
even when one responds more slowly.

## Outbound calls

A `journeys` entry identifies an `entry` route. Its optional `alias` is
a shorthand for sources. Each call needs an `id` unique within the entry
and a `target` in the form `actor.route`. The actor must declare the matching
connection and protocol. Use `count` for copies (default 1) and
`probability_ppm` for a branch (default 1,000,000). Zero disables a call.
Every required copy has to succeed. Separate calls can run concurrently.

### When one call needs another call's result

Set `after: [quote]` on a payment call to wait for every copy of `quote`.
Prerequisites must be unconditional. A failed prerequisite blocks the next call.
References can point forward. Cycles are rejected. The [chain fixture](../../tests/fixtures/chain)
shows both steps.

## Events

In the [timeout example](../../examples/timeout/scenarios.yaml),
`{target: orders, at: 400ms, duration: 200ms, extra_ms: 3}` affects work
admitted from 400 ms up to 600 ms. A request still waiting at 400 ms can
be affected. A request already processing keeps its sampled time.

Use one effect per interval. Intervals for the same actor cannot overlap.
Adjacent identical effects compile to one interval.

| Effect | Meaning |
| --- | --- |
| `extra_ms` | Add time to processing at that actor. |
| `latency_multiplier` | Multiply the inferred processing time, keeping network and queue time separate. |
| `workers` | Reduce capacity per replica. Existing work keeps its workers. |
| `unavailable_replicas` | The first N replicas reject new traffic. Cached destinations and existing sessions can still direct calls to them. |
