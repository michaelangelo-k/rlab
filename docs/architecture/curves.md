# How rlab constructs a latency distribution

An endpoint can report p90 of 15 ms and p99 of 50 ms. How often would
a 40 ms deadline expire? At least 90% of durations fit and at least 1%
reach the deadline. The observations leave room for both a 2% and an
8% timeout rate. Fitting a curve gives a specific answer **under an
assumption** about the missing measurements.

## What the inputs measure

`latency_ms` describes elapsed time at one observation boundary,
including time spent waiting on downstream calls. Choose the boundary
that produced the measurements. The default `server` starts on arrival
at the destination. `handler` starts when a worker begins serving the
request. `client` includes the caller's wait to acquire a connection
and the trip across the network. The [calibration procedure](calibration.md)
uses this distribution to estimate how much work the scheduler must
assign to the endpoint itself. Supplying the inclusive latency as
`local_work_ms` would charge for some dependency waits twice.

These two fields express the same measurements in different forms.
Use one form per endpoint.

```yaml
latency_ms: {p50: 10, p90: 15, p99: 50, p99.9: 100}
```

```yaml
latency_ms:
  boundary: server
  points:
    - {percentile: p50, value: 10}
    - {percentile: p90, value: 15}
    - {percentile: p99, value: 50}
    - {percentile: p99.9, value: 100}
```

A scalar such as `latency_ms: 10` means every observed duration is
10 ms. For exact counts at each millisecond, supply a histogram instead.

```yaml
latency_ms:
  boundary: handler
  histogram:
    - {value: 10, count: 950}
    - {value: 25, count: 40}
    - {value: 50, count: 10}
```

Here, 40 of 1,000 observations took exactly 25 ms. Each count belongs
to one duration. Cumulative bucket counts and coarse interval counts
do not identify these frequencies. The histogram must have distinct
durations with positive counts. The compiler sorts by duration and maps
each cumulative count to the largest covered rank on a million-point
grid. Every bin must account for at least one part per million.
For a non-integral timeout fraction, the reported bounds round
outward so the interval contains the exact empirical proportion.
A scalar or histogram already specifies the entire distribution.

## From sparse observations to a curve

The compiler sorts percentile names by numeric rank. A percentile
has at most four fractional digits. On the internal scale p0 is 0,
p50 is 500,000 and p100 is 1,000,000. Ranks must be distinct and the
latencies cannot decrease as rank increases. An explicit p0 fixes the lower endpoint. Otherwise the first probe
starts at 0 ms and the fit uses the smallest observed sum of admission
wait and required downstream time. That sample minimum is an inferred
floor for this model. It can change if we collect more observations. When p100 is absent, the configured
timeout supplies the upper endpoint. The compiler rejects observed values above this
timeout. These added endpoints constrain
the model and stay out of the list of measured percentiles.

A measurement at the timeout can represent an interrupted observation.
The scheduler expires a deadline on equality. A server may keep
processing after the caller disconnects, so this endpoint carries no
information about how long abandoned work would take to complete.

For a requested rank `r` between observations `(a,x)` and `(b,y)`,
write `S(r) = 1,000,000 − r`. Define the weight

```text
w = log(S(a) / S(r)) / log(S(a) / S(b))
```

The survival count at p100 would be zero. In the last interval only,
use `S(r) = 1,000,001 − r` at all three ranks. This assigns one unit
of survival at the upper endpoint and keeps the logarithm finite.
It is an assumption about the unseen tail. Measure a percentile
closer to the deadline to reduce the interval where it matters.

Both percentile forms accept an optional `interpolation` field.
If omitted, the baseline uses `exponential`. A sensitivity run can
then apply an alternative. An explicit choice fixes the curve.

| Curve | Duration before rounding |
| --- | --- |
| `exponential` | `x + w × (y − x)` |
| `power` | `x × (y / x)^w` when x is positive. Use exponential when x is zero. |
| `linear` | `x + (r − a) × (y − x) / (b − a)` |
| `step` | `y` for every rank in `(a,b]` |

Each observed rank returns its exact duration. Between observations
the result rounds **up** to the next whole millisecond. Applying the
four formulas to the first example, with a baseline timeout above
100 ms and a hypothetical deadline of 40 ms, gives these counts.

| Curve | Duration at p95 | Ranks reaching 40 ms out of 1,000,000 |
| --- | ---: | ---: |
| Exponential | 26 ms | 20,620 |
| Power | 22 ms | 16,084 |
| Linear | 35 ms | 38,286 |
| Step | 50 ms | 100,000 |

The 40 ms test compares the **rounded** result to 40. An unrounded
duration of 39.1 ms already reaches the deadline. These counts describe
the fitted marginal distribution. To work out how often a caller
actually times out, the simulation must also account for scheduling,
resource contention, correlations and the observation boundary.

## Deterministic lookup

A draw selects one of the ranks 1 through 1,000,000. A binary search
finds the first observation covering that rank. The lookup shares a
fixed table of binary logarithms across all profiles. Integer squaring
produces the table at compile time. Normalizing the argument into
`[1,2)` and evaluating four terms of the logarithm series around the nearest
lower table entry avoids platform math-library differences. The table
has 4,097 entries with 59 fractional bits each. Results are fixed-point
approximations of the real-valued formulas. Where the ideal duration
is very close to a tick boundary, rounding can differ by one tick.
The power curve finds the smallest whole duration satisfying the
logarithmic inequality by binary search. Each profile stores its
observations and at most two added endpoints. Memory use is independent
of both the timeout and the number of simulated requests.

The timeout bounds use only the supplied observations. For a deadline
`d`, the highest rank known to fall below `d` gives the upper bound
on timeouts. The lowest rank known to reach `d` gives the lower bound.
Use 0% or 100% where the corresponding evidence is missing. In the
example, the interval is 1% to 10% under **every** interpolant. These
are conservative bounds on the measured distribution. Their use
requires consistent measurement boundaries and representative samples.
A histogram of successful responses alone omits timed-out requests.
