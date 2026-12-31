# Which properties should hold?

The built-in checks use capacities and deadlines already declared in the scene.
Only the owner of the system can supply a latency or availability objective for a
specific operation. For the [API example](scene.md) you might supply

```yaml
invariants:
  - name: page_latency
    target: api.get
    metric: latency
    percentile: 99
    window: 10s
    max: 250ms
    min_samples: 100
  - name: page_availability
    target: api.get
    metric: success_rate
    window: 10s
    min: 99.9%
```

The two rules answer different questions. If slow calls time out, the
successful p99 can improve while customers receive more errors. In the
[retry example](../../tests/fixtures/retry), 100 caller failures disappear
from the latency population. Read the failures column alongside the percentile.

## Built-in layer

The CLI embeds [base_invariants.yaml](../../base_invariants.yaml) at build time.
Every validation, run and replay loads it. User rules are additive. They
cannot replace a built-in check. Rebuild after changing the built-in file.

| Check | Exact condition for a finding |
| --- | --- |
| `database_pools_fit_capacity` | All configured client pools together allow more open sessions than the database fleet supports. If their minimums alone exceed capacity, the finding identifies that stronger condition. |
| `database_connection_utilization` | A database replica reaches 95% of its required `max_connections`. Open sessions include idle ones. Integer cross-multiplication handles fractional thresholds. |
| `connection_pool_utilization` | A client pool has leased all its permits. Acquisition takes a permit before attempting to open a session. Even a failed open can briefly use the last permit. |
| `worker_utilization` | All workers on a replica are occupied for one continuous second. |
| `queue_utilization` | A bounded worker or pool queue is full for one continuous second. A zero-capacity queue rejects excess work immediately and has no utilization ratio. |
| `retry_budget_fits_deadline` | The longest chain of prerequisite budgets plus this call's attempts and maximum backoffs exceeds the incoming deadline. The comparison uses the full reservation even with deadline forwarding. |
| `connection_acquisition_fits_timeout` | A pool that supports waiting allows a longer acquisition wait than the attempt timeout. |
| `latency_below_timeout` | An external request or downstream attempt is still live at its deadline. Expiry wins a tie with completion. A recovered retry cannot erase that expiry. |

### What can fail before the first request?

`rlab run --validate-only` evaluates the declared configuration. A finding here means a
configuration constraint failed, even if the test traffic would complete
without errors. In a `run` report, these findings have `first_ms: null`.
Findings with a timestamp describe what happened during that particular run.
Both kinds can cause exit code 1.

Consider a database that permits 400 connections. Checkout can open 136
sessions. Every search replica can open 22 more. Twelve search replicas
bring the total to 400, an exact fit. Adding one replica raises the
ceiling to 422, so validation reports a 22-session excess. The
[`database_capacity` fields](exploration.md) identify
the clients and pool sizes behind the total. Count each configured pool
once, even if several routes share it or the scenario never calls it.
When replica counts vary, RLab checks the largest shortfall for full pools
and for warm minimums separately. If warm minimums alone exceed the
database limit in any allowed deployment, the finding identifies that
deployment.

A similar distinction matters for deadlines. Suppose A waits five seconds
for B. Each time B calls C, it allows three seconds. One immediate retry
brings the total reservation to six seconds. If the first attempt fails
after three seconds, only two seconds remain before A gives up. Forwarding
the deadline enforces that limit. It cannot make a retry that needs two
and a half seconds finish in time. Without forwarding, B could keep
working for another half second if it ignores disconnects. If B honors
disconnects and the cancellation takes 250 ms to reach it, B would
stop 250 ms after A gives up. A forwarded deadline lets B stop on time
even when the cancellation arrives late.

The check charges network delay and connection acquisition inside each
attempt's timeout. It adds the largest permitted backoff
between attempts. If the reservation exactly fits, validation allows it.
A response arriving exactly at the deadline still loses to expiry in the
simulation. Times in findings use decimal milliseconds. For example,
a pool that can wait 10800000.000000001 ms exceeds a 10800000 ms timeout
by one picosecond.

Each entry in `after` must be a string matching a call ID. For an ID
written as `"1"`, use `after: ["1"]`. An unquoted number is invalid.

For the [promotion](../../tests/fixtures/chain), the quote and authorization
each have an 80 ms attempt timeout. With the dependency, reserving both
requires 160 ms. Without it, their budgets overlap and require 80 ms.
Validation flags the 160 ms reservation against checkout's 100 ms deadline.
The run shows how often it matters. Only quotes during the slowdown take
60 ms, leaving 40 ms for a 60 ms authorization. All other quotes return
in 20 ms and the authorization fits.

When checking a deeper hop, the validator keeps paths where a prerequisite
could return early. It never assumes that every prerequisite consumes its full
budget. The [formal rules](../formal/specification.md#propagated-budgets-at-configuration-time)
give the two calculations. A call with zero probability never contributes
a path. A path that depends on a probabilistic call is marked conditional.
Repeated calls along the same named path produce one finding. For the
tightest incoming budget, the evidence shows the longest violating required
reservation if one exists, otherwise the longest violating optional one.

Utilization findings count threshold crossings or sustained episodes per
resource. Timeouts count individual expiries. Output distinguishes checks that
lack applicable resources. A database with no specified limit is invalid input.

## User layer

Use a top-level `invariants` list, which may be empty. Every entry needs a unique
`name` made of ASCII letters, digits, dots, underscores or hyphens, a `target`
such as `checkout.submit` or `catalog.read`, a `metric` and a positive `window`.
A target identifies an operation across all replicas. There is no global
latency default. The optional `min_samples` is a positive integer, default 1.

| Metric | Additional required fields | Population and comparison |
| --- | --- | --- |
| `latency` | `percentile` (decimal 0–100), `max` (positive duration) | Nearest rank among **successful** attempts. Fails strictly above the limit. |
| `success_rate` | `min` (0%–100%, up to four decimal places) | Successful completions divided by all attempts. Fails below the minimum. |
| `attempts` | `max` (nonnegative integer) | Counts all starts, including retries. Fails above the limit. |
| `failures` | `max` (nonnegative integer) | Counts unsuccessful attempts including cancellations. Fails above the limit. |

Each observation belongs to the window in which the operation **started**.
A 10-second window includes starts at or after zero and before 10,000 ms. A start at
9999 ms that completes at 10149 ms contributes to the first window. Windows
are consecutive and aligned to zero. A partially filled final window is
evaluated after the drain. Empty gaps have no observations. A rule with no
observations or too few eligible samples in a populated window is insufficient.

The CLI labels a user finding with the exclusive end of its start window.
In JSON, `window_end_ms` is that label. `first_ms` gives the earliest frame
where the window has closed and all those results are available. Replay at
that instant. The `user.` prefix keeps objectives separate from built-in checks.
