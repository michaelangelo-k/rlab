# Inverse response-time curves

Suppose a route reports `latency_ms: {p90: 10, p99: 100}`. Is its p95
below 50 ms? Both curves that RLab tests during [calibration](calibration.md#how-a-fit-is-constructed)
match the supplied times exactly. They give different answers at p95.

![At p95, exponential interpolation gives 37.1 ms, below the 50 ms limit. Linear gives 60 ms and the step rule gives 100 ms.](curves.svg)

Follow the vertical line at p95. It lies $5/9$ of the way from p90
to p99. Linear interpolation adds that share of the 90 ms increase to
the starting time, giving $10 + 90(5/9) = 60$ ms.

The exponential curve uses the fraction of ranks above each percentile.
That fraction falls from 10% at p90 to 5% at p95 and 1% at p99. Before
rounding, each halving adds the same amount of time. Moving from p90 to
p95 adds as much as moving from p95 to p97.5. At p95 the estimate is
$10 + 90\log(10/5)/\log(10/1) \approx 37.1$ ms.

For comparison, the dotted line shows the step rule RLab uses for
[network delay distributions](../manual/scene.md#distributions). The open
circle excludes p90 itself. The step returns 10 ms at p90 and 100 ms
for every rank after p90 through p99.

## From a draw to a response time

RLab stores each supplied percentile $p$ and response time as a point
called a knot. Its rank is $p \times 10^{10}$ out of $R = 10^{12}$.
A uniform 64-bit draw $d$ selects the rank
$r = 1 + \lfloor dR / 2^{64} \rfloor$. At a knot the inverse cumulative
distribution function $Q(r)$ returns the supplied time. RLab infers any
missing p0 or p100 endpoint during calibration.

Between knots $(a,x)$ and $(b,y)$, with times in picoseconds, RLab computes

$$Q(r) = x + \left\lceil (y-x) w(r) \right\rceil, \qquad a < r < b.$$

The step rule uses $w(r)=1$. The linear weight is $w(r)=(r-a)/(b-a)$.
The exponential weight is

$$w(r) = \frac{\log((E-a)/(E-r))}{\log((E-a)/(E-b))}.$$

Here $E=R$ unless the interval ends at p100. In that case $E=R+1$
keeps the logarithm finite. For unequal times the exponential curve
steepens toward the upper knot. Equal times give a constant interval.
The [interpolation code](../../src/input/timing/measured.rs) uses wide integer
products and fixed-point logarithms to keep rounding reproducible.
See [rank selection](../../src/input/timing.rs) and [rank tests](../../src/input/timing/tests.rs).

## What the supplied percentiles establish

If a timer covers just the receiver's response time, a response at or
after its deadline is late. With a 50 ms deadline, the supplied p90
of 10 ms puts an upper bound of 10% on the late fraction. The supplied
p99 of 100 ms puts a lower bound of 1% on it. A measurement closer to the
deadline can narrow those bounds. A caller's [actual timeout](../manual/scene.md#outbound-connections)
also includes its pool wait and outbound transit.
