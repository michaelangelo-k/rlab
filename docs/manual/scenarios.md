# Drive the system with `scenarios.yaml`

The [scene example](scene.md) gives the API four replicas. To estimate
database demand we also need the API request rate and the number of reads
per request. This scenario sends 1,000 requests per second to `api.get` and
asks for two reads per request. With no failures or retries, that produces
20,000 reads in ten seconds.

```yaml
scenarios:
  - name: browse
    duration: 10s
    seed: 42
    workload:
      - journey: load_page
        rps: 1000
        deadline_ms: 500
    journeys:
      - entry: api.get
        alias: load_page
        calls:
          - target: data.read
            count: 2
```

Each scenario starts with fresh replicas, empty queues and a fresh random
generator. Include 1–128
entries in the `scenarios` list.
A duration is an unsigned integer followed immediately by `ms`, `s` or
`m`. For half a second write `500ms`.

| Field | Values and default | What it controls |
| --- | --- | --- |
| `name` | Required, unique in this file | Select this scenario by name in the CLI and identify it in reports. |
| `duration` | Required, 1 ms to 24 h | Time during which the scenario can generate requests. After the final tick, remaining work drains. |
| `seed` | Unsigned 64-bit integer, default 0 | Controls workload, routing, latency, jitter and conditional calls. Adding retries leaves the offered load unchanged. Keep streams and call steps in the same order to compare corresponding requests. |
| `workload` | Required list of 1–4,096 streams | When external callers start work. Overlapping streams add traffic. |
| `journeys` | Optional list, empty by default | Outbound calls each service route makes in this scenario. |
| `events` | Optional list of up to 4,096 changes | Temporary conditions affecting one service or database. |

## Calibrating measured requests

A scenario describes a test workload. Calibration needs the workload
that produced the measured `latency_ms` values. If you describe one
scenario, rlab uses its workload and call graph with the temporary
events removed. If you supply several scenarios with measured routes,
name one event-free scenario as the baseline. This lets you measure a
healthy system once, then change traffic or add faults without treating
the new delays as part of normal processing.

The optional `calibration` block sits beside `scenarios` at the top
level of the document. For a complete pair of workloads, see the
[calibration example](../../examples/calibration/scenarios.yaml).

```yaml
calibration:
  baseline: steady
  seeds: [23, 71]
  lead_percent: [0, 45, 50, 100]
  correlation: [independent, aligned, staggered]
```

| Field | What it controls |
| --- | --- |
| `baseline` | Name of the scenario that represents the conditions under which the measurements were taken. |
| `seeds` | Repeatable samples of the same model. The default uses the scenario seed. |
| `lead_percent` | How much of the time left after accounting for waits and required calls can pass before the first downstream launch. For dependent routes the default tests 0, 50 and 100. |
| `correlation` | How simultaneously sampled durations relate to each other. With several varying measurements the default tests independent draws, slow responses together (`aligned`) and slow responses on different requests (`staggered`). |

Supply 1–64 distinct entries in each list you set. The product of seed,
lead, curve and correlation counts must be at most 64 trials. Each lead is an
integer from 0 to 100. Independent draws vary by attempt. Aligned first
attempts use their parent’s rank. Staggered first attempts shift every
other answer slot by half the rank range. Later retries draw fresh ranks.

When multiple measured routes make downstream calls and both 0% and
100% are included, rlab uses any remaining trial budget to vary one
parent at a time. In those trials the named `sequential_route` uses
100% lead while the other routes launch immediately. This can expose
contention between callers that a uniform shift would miss. Inspect
the reported assumptions to see which combinations actually ran.
If the budget omitted mixed schedules, `untested_models` gives the
count and a run with no violations exits incomplete.

For example, the baseline API takes 100 ms and its only dependency
takes 80 ms. With no other waiting, the API can delay the call by at
most 20 ms. A lead of 0% lets the API do 100 ms of local processing
while the call runs. At 100% it works for 20 ms, sends the call and
spends the remaining 80 ms waiting. Both reproduce the observation.

Now add 20 ms to the dependency. At 0% the API can still finish
in 100 ms. At 100% it needs 120 ms and exceeds its 110 ms deadline.
A 45% lead adds 9 ms before dispatch, so the response arrives at 109 ms.
At 50% the result would arrive at 110 ms and the caller times out.
These timing cases have no assigned probabilities. A useful
next measurement is the elapsed time between worker admission and the
first downstream call.

Sparse percentile measurements also leave the shape of the curve open.
Unless the scene explicitly specifies an interpolation, the default
comparison tests `exponential` and `power`. See [latency curves](../architecture/curves.md)
and [calibration](../architecture/calibration.md) for what the model can infer.

By default, the baseline uses the lower bound of a replica range.
If the measurements came from a different deployment or policy,
supply its scene with `--baseline-scene PATH`. The two scenes must have the same route
names, protocols and measured `latency_ms` values. Every measured
route must be reachable in the baseline. The shortest configured
incoming timeout bounds its curve there. The proposed deployment
runs with the fitted timings held fixed. Read the [trial evidence](../reference/api.md#read-calibration-evidence)
to see which assumptions changed the outcome.

## Workload streams

For every interval below, the start is included and the end is excluded.
A stream or event must fit entirely inside the scenario.

| Field | Values and default | What it controls |
| --- | --- | --- |
| `journey` | Required alias or qualified service route | Start at a named journey such as `load_page` or directly at `api.get`. A database operation cannot be an entry point. |
| `rps` | Required positive integer or distribution, peak at most 1,000,000 | Requests per second for the whole stream. The ingress router distributes these across available replicas. |
| `rps.window` | Required for a distribution, 1 ms to 24 h | How long to hold a sampled rate. The first draw occurs at the stream's start. |
| `rps.points` | Required list for a varying rate, including `p100` | Pair each `percentile` with a `value` in requests per second. Use the [discrete distribution rules](scene.md#distributions) for network delays. Zero is allowed in some windows if the peak is positive. |
| `start` | Duration from scenario start, default `0ms` | First tick that accrues traffic. |
| `duration` | Positive duration, default remaining scenario time | Length of this stream. Short streams can describe bursts. |
| `deadline_ms` | Required for measured entry routes, otherwise optional, 1–86,400,000 | Time from request creation until the external caller gives up. Omitting it on a route with explicit local work leaves only the downstream timeouts. |

Each tick adds one thousandth of the current rate to the stream's pending
request count. The engine submits the whole requests and carries the
fraction into the next tick. At 2,500 RPS this gives two requests in the
first millisecond, three in the next, then two again. A stream can end with
a fraction left over. A 100 ms stream at one request per second generates
zero requests. A whole scenario with no requests is marked incomplete.

To add a burst to a variable background load, replace the workload in the
first example with these two streams. The burst adds 500 requests between
2,000 and 2,100 ms.

```yaml
workload:
  - journey: load_page
    rps:
      window: 1s
      points:
        - {percentile: p50, value: 500}
        - {percentile: p90, value: 1000}
        - {percentile: p100, value: 2000}
  - journey: load_page
    start: 2s
    duration: 100ms
    rps: 5000
```

## Outbound calls

Each journey describes what one service route calls. In the example above,
`entry: api.get` selects the route. The optional alias `load_page` lets the
workload refer to that route by the name of the journey. To describe another hop,
add a journey for the downstream service route. The
[volume example](../../tests/fixtures/volume/scenarios.yaml) includes four calls
from one page to three services. Two calls go to different routes on B.
Each route has its own outbound list, even though they share a pool.

| Field | Values and default | What it controls |
| --- | --- | --- |
| `entry` | Required qualified service route | Each route may have only one definition per scenario, regardless of caller. |
| `alias` | Optional name, unique within this scenario | An additional name a workload or the `--journey` selector can use for this entry. |
| `calls` | Optional list, empty by default | Work issued by this route. `calls: [{target: data.read}]` issues one unconditional call. Dependencies must form an acyclic graph of at most 64 route levels. |
| `target` | Required on each call | Qualified destination route or operation. The source service needs a connection to that actor in the scene. |
| `count` | 1–10,000, default 1 | Number of calls. The total across a route's list cannot exceed 10,000 before retries. |
| `id` | Optional name, unique within this list of calls | Identify a step for later reference. Use the same naming rules as for routes. Two steps can invoke the same target. |
| `after` | Optional nonempty list of distinct step IDs | Wait until every copy of every named step has succeeded. References may point forward. Cycles, unknown IDs and probabilistic prerequisites are rejected. |
| `probability_ppm` | 0–1,000,000, default 1,000,000 | Conditional execution in parts per million. Set 250,000 to select roughly one in four calls. The engine draws separately for each copy listed by `count`. |

Calls without prerequisites can begin together. With `local_work_ms`
they become eligible when the parent gets a worker. For a route with
measured `latency_ms`, [calibration](../architecture/calibration.md)
determines how much local work precedes those calls. They may wait for a connection, travel across the network and then
wait for a remote worker. The parent can complete successfully only after
its local work and all required calls finish.

### When one call needs another call's result

In the [checkout scenario](../../tests/fixtures/chain/scenarios.yaml), payment
authorization needs a price. The quote usually takes 20 ms. During a
promotion it takes 60 ms. A hard-coded 20 ms offset would let payments
start 40 ms before the price is known. Make eligibility depend on the
actual result instead.

```yaml
journeys:
  - entry: checkout.submit
    calls:
      - target: pricing.quote
        id: quote
      - target: payments.authorize
        after: [quote]
```

The payment attempt starts its own timeout only when launched. Waiting for
the quote consumes part of checkout's deadline and holds a checkout worker.
It uses no payment connection. For `after: [quote, stock]`, the later
success determines the start. If `stock` has `count: 3`, all three answers
must arrive. A retry can supply a missing answer. Once attempts run out,
checkout fails and the dependent step never launches.

The engine samples conditional copies at worker admission. A conditional
step can wait for others, but a step named in `after` must always run.
This keeps a skipped step from being mistaken for a successful result.
The model tracks success and timing. It does not interpret the quote amount.

## Events

To slow the database for two seconds, add this beside `workload` in the
`browse` scenario. A query that starts processing at 3,999 ms keeps the latency
already sampled for it. A query that enters the queue then and acquires
its worker at 4,001 ms incurs the extra 50 ms.

```yaml
events:
  - at: 4s
    duration: 2s
    target: data
    extra_ms: 50
```

Each event requires `at` (duration since the scenario started), `duration`
(positive), `target` (one actor name) and exactly one of these effects.
Events on the same actor cannot overlap. Adjacent intervals are valid.

| Effect | Values | What changes |
| --- | --- | --- |
| `extra_ms` | 1–86,400,000 | Add this many milliseconds to local work sampled during the event. |
| `latency_multiplier` | Integer 1–1,000 | Multiply the sampled local time. No adjustment to queueing or network time. |
| `workers` | 1 through the scene's worker count | Temporarily reduce each replica's capacity. Existing work keeps its workers. Waiting requests can advance as capacity returns. |
| `unavailable_replicas` | 1 through the scene's replica count | The first N replicas reject new traffic. Cached endpoints and idle sessions can still direct calls to them. Already admitted work can finish. |
