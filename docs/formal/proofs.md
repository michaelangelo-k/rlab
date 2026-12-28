# What the transition rules guarantee

These are mathematical arguments about the [specified transitions](specification.md).
They assume exact nonnegative integers, valid inputs and fresh identities. A
machine check of a finite instance backs the first argument. The
[coverage table](coverage.md) explains the limits of each claim.

## Can an expired waiter take the last connection?

Consider a pool with one permit. Request A owns it. B and C are waiting,
in that order. At millisecond 20, A finishes and B reaches its acquisition
deadline. With either FIFO or LIFO, the only eligible recipient is C. A
late response for A must leave C's lease intact.

More generally, let a resource have fixed capacity `c`, waiting bound
`b`, owners `H` and ordered queue `Q`. The following claims hold after
every transition.

1. Each permit has at most one owner. Each ticket appears at most once
   across owners and waiters.
2. The number of free permits is `c − |H|`. Queue length is at most `b`.
3. If any ticket waits, all permits are occupied.
4. A closed acquisition never owns or waits for a permit again.

**Proof by induction over resource transitions.** Initially every permit
is free, and the queue and set of closed tickets are empty. A new ticket
can take one free permit, join the queue when it has room and no permit
is free, or leave rejected. Freshness excludes duplication. These cases
change the free count by −1, 0 and 0 respectively. A repeated submission
changes nothing.

On a release or expiration batch, take the union of expiring holders and
returning holders, counting a ticket in both sets once. Remove these
`r` holders and filter expired waiters out of the queue. Denote the
remaining queue by `Q′`. The number of free permits before transfer is
`f = c − |H| + r`. Move `k = min(f, |Q′|)` distinct tickets from the
eligible end of the queue to distinct free permits.

The new owner count is `|H| − r + k` and the free count is `f − k`.
Their sum is `c`. If any waiter remains, then `k = f`. The queue only
shrinks. Inductive disjointness and removing before inserting exclude
duplicate grants. Only surviving waiters can move into ownership. Closed
tickets cannot reenter because neither transition creates a fresh identity
for an old ticket. This establishes all four claims, including the case
where expiration and release coincide.

The proof applies to fixed permits. Reducing the worker limit below current
occupancy may leave existing work running. In that case the admission guard
is `busy < current_limit` and the number of new grants is at most
`max(0, current_limit − busy)`. A database connection may stay open while
its permit is free. The argument about exclusive use alone cannot bound
the number of idle database sessions across many client pools.

## How long can retries run?

Write `m` for the maximum attempt count including the first, `a` for the
per-attempt timeout, `d` for the initial delay and `c` for the delay cap.
The wait before attempt `j + 1` is bounded by

| Policy | Maximum wait `b(j)` for `j ≥ 1` |
|---|---|
| Fixed | `min(c, d)` |
| Linear | `min(c, j × d)` |
| Exponential | `min(c, 2^(j−1) × d)` |

Full jitter allows integer waits from zero through this bound. A caller
waiting for a logical call spends at most

$$
B(m) = ma + \sum_{j=1}^{m-1} b(j)
$$

milliseconds from the launch of the first attempt through the last
response or expiry, assuming immediate timeout handling. A receiver can
still be using resources after this interval.

**Proof.** Attempt one consumes at most `a`, including any pool wait.
After `j` complete attempts, another attempt can add at most `b(j)` of
backoff and another `a` of execution. This gives the bound by induction.
The only transition that adds an attempt requires the previous attempt
to have failed, the call to be open and the launched count to be strictly
below `m`. Incrementing that count before dispatch preserves the bound
even for immediate failures and zero backoff. An enclosing deadline can
only shorten the time spent waiting for the result.

The budget starts at the first launch. A caller can already have
spent time waiting for a worker, processing locally and waiting for
prerequisites. A full retry schedule can extend past its deadline
despite many executions succeeding on the first attempt. The static
inequality alone gives no failure rate.

## Which budgets need to reach the next route?

For a given caller and deadline visibility, the configuration check
compares the nominal span `wᵢ + Bᵢ` with a budget `p`. If the span
exceeds `p`, it exceeds every smaller budget. For a fixed budget,
the largest span among steps to one destination therefore suffices.
Keeping separate maxima for required and optional steps lets the
report identify an excess that occurs on the required path even if
a longer, optional path exists.

The timer a caller sets and the timer its receiver can forward need
separate accounting. Suppose A waits 2 ms for B and hides this deadline.
B forwards a 20 ms budget to C. If B continues after disconnection, it
can still start C at 4 ms and allow it all 20 ms. Forwarding A's limit
to B would prohibit the launch. The nominal 20 ms reservation exceeds
A's 2 ms in both configurations.

To compute the visible limits, visit callers before their destinations.
An external invocation contributes its visible deadline, or infinity if
hidden. Assume the current route has the visible budgets of all incoming
paths under the static assumption of no time elapsed before launch.
For an outgoing timeout `a` and visible limit `p` the next caller's timer
is bounded by `min(a,p)` when forwarding, and `a` otherwise. The
recipient receives that limit when forwarded and infinity otherwise.
These rules also apply when `p` is infinity. A path is conditional if
an ancestor or the outgoing step requires a probabilistic choice.

Equal budgets with the same conditional flag give equal outputs. For
increasing `p`, once the output reaches `a`, larger inputs cannot change
it. At that point scanning can stop if the path is already unconditional
or the outgoing step is itself conditional. Otherwise a later path can
still supply unconditional evidence. Taking the union over predecessors
establishes the propagation rule by induction. A reservation is an
allowance. Subtracting the entire reserved time of a prerequisite here
could conceal a later call that an early reply actually releases.

## Can two replies complete the same request?

For each attempt identity consider two bits, `answer pending` and
`execution live`. Both start set. Ordinary completion clears both.
Disconnect either clears both or clears the first while the receiver
continues. Retiring a disconnected receiver clears only the second bit.
Only a transition clearing the first bit can notify the caller. No
transition sets a cleared bit again. By induction over deliveries this
allows at most one terminal answer and at most one physical retirement
per identity. A retry gets a fresh identity. The same argument applies
one level up, even if several dependencies finish on the same tick.
Eventual completion also requires a run that advances through drain.

An attempt with deadline `D` can accept a success only at `t < D`.
The expiry phase closes the answer before callbacks at `D`. The preceding
argument rules out success on every later tick. The equality case matters
even when the two events were scheduled in the opposite order.

For a receiver retiring at `r` after a caller stops at `d`, the interval
`[start, r)` partitions into `[start, d)` and `[d, r)`. Hence a drained
run's total operation time is the sum of caller-observed lifetimes plus
all detached milliseconds. Even if an earlier attempt overlaps its retry,
the identity counts both occupations exactly once. Queued work counts
toward this total before it acquires a worker.

## Can an early reply release a dependent step?

Order the call steps topologically. For each prerequisite maintain the
count of its copies without a successful answer. An unsuccessful attempt
with retries left leaves the count unchanged. A successful answer reduces
it once, by the previous argument. A final failure ends the enclosing
execution and rules out any further launch under that execution.

By induction on answers, the count reaches zero exactly when all copies
have succeeded. Each distinct prerequisite can therefore discharge its
dependency once. Applying the same argument to the number of unsatisfied
prerequisites gives a unique eligibility instant, the latest success.
All initial steps share the first dispatch tick, so a prerequisite
answer cannot precede dispatch. Induction over the topological order
covers forks, joins and shared prerequisites. Equal completion times
and declaration order do not change this eligibility formula for given
response times. Queue contention can change the response times themselves.

For the [static bounds](specification.md#propagated-budgets-at-configuration-time),
measure time from the first dispatch. A step without prerequisites
launches at zero and, if successful, finishes by `Bᵢ`. Suppose each
successful prerequisite `j` answers by `wⱼ + Bⱼ`. The latest of
those bounds is `wᵢ`. The retry argument then bounds step `i`'s final
successful reply by `wᵢ + Bᵢ`. A copy waiting in a pool or a remote
worker queue is covered by its attempt timer, so the bound holds for
all required copies. It excludes any wait before initial dispatch and
any local processing that continues after the last reply.

## What does a feasible calibration establish?

Consider a baseline sample of `n` successful requests. For each, the
measured duration must cover both the wait included before worker
admission and the elapsed time from initial dispatch to the final
required answer. Let `X` be the sum of those two disjoint intervals.
Given `n` target durations `P`, can we pair the two lists so that each
request has enough time? Sort both in increasing order.

$$
\exists\ \pi\ \forall i:\ X_i \le P_{\pi(i)}
\quad\Longleftrightarrow\quad
\forall i:\ X_{(i)} \le P_{(i)}.
$$

The sorted pairing proves sufficiency. If `X₍ᵢ₎ > P₍ᵢ₎`, the first
`i` targets must draw from at most `i − 1` eligible requests, which
proves necessity. This statement concerns exact pairing of two finite
lists. It does not prove that the simulator can reproduce a measured
distribution. A schedule inferred from one pass can change when
requests join a queue in the next pass. The [calibration check](specification.md#inclusive-latency-calibration)
must evaluate the resulting baseline again.

Even an exact fit leaves a choice of schedule. Suppose a parent
responds in 100 ms and its only dependency takes 80 ms. Assume no
other waits. The parent can dispatch immediately while doing 100 ms of
local work. It can also spend 20 ms on local work before dispatch and
wait for the reply. Both schedules yield the same baseline.

Hold the schedule fixed and increase the dependency to 100 ms.
For an initial delay `d` and local duration `L`, a successful response
would take `max(L,d + 100)` ms. The caller expires at 110 ms. For the
following schedules the deadline decision follows without relying on
any simulator output.

| Delay before dispatch | Local duration | Baseline | Earliest complete reply after slowdown | Caller outcome |
| ---: | ---: | ---: | ---: | --- |
| 0 ms | 100 ms | 100 ms | 100 ms | Success |
| 9 ms | 100 ms | 100 ms | 109 ms | Success |
| 10 ms | 100 ms | 100 ms | 110 ms | Timeout |
| 20 ms | 20 ms | 100 ms | 120 ms | Timeout |

The last column follows from expiry winning a tie. Cancellation can
stop the receiver before the hypothetical reply. Since the baseline
durations agree in every row, those durations alone cannot identify
the original schedule. A measurement of the interval from worker admission to
dispatch would distinguish the four cases. The fraction of these
schedules that time out has no interpretation as an incident probability.

## Can sampling shift an exact histogram boundary?

Suppose half the recorded parent durations are 10 ms and half are
50 ms. Its dependency always takes 5 ms, with no other wait. In the
sequential schedule the correct local durations are 5 ms and 45 ms,
selected by the same rank boundary as the parent. A particular seed
can produce 510 low draws out of 1,000. Replacing the rank boundary
of 50% with the sample fraction of 51% would give those durations a
different distribution under the next seed.

The [fitted schedule](specification.md#inferring-a-schedule) stores one
constant dependency estimate of 5 ms in this case. Each new draw
selects the parent duration directly from its supplied histogram.
Subtracting the estimated 5 ms and then waiting for the actual 5 ms
reconstructs that draw exactly, regardless of the fraction of low
draws in the calibration sample. The argument relies on the constant
cost. With variable estimates, the empirical breakpoints themselves
can depend on the calibration seed.

## What can a few percentiles tell us about a deadline?

Let `M = 1,000,000` and `Q(k)` be nondecreasing for `1 ≤ k ≤ M`.
A supplied knot `Q(a) < D` implies at least `a` ranks finish strictly
before deadline `D`. A supplied knot `Q(b) ≥ D` implies that every rank
from `b` onward reaches expiry. Taking the largest such `a` (or zero)
and the smallest such `b` (or `M`) gives conservative bounds
`M − b ≤ count(Q ≥ D) ≤ M − a`. The lower bound discards one rank
to also cover the case of no observed knot at or above the deadline.
The same reasoning applies to a continuous quantile function where an
individual rank has zero mass. A synthetic timeout endpoint adds no
measurement.

For p90 = 15 ms and p99 = 50 ms, between 1% and 10% of the measured
distribution can reach 40 ms. Different curves through those observations
can therefore disagree on a deadline. The bounds apply at the declared
measurement boundary. A caller also waiting for a pooled connection
may see a different distribution.

## What makes a reported percentile a violation?

Let `n > 0` be the eligible successful attempts in one window, ordered
by duration, and let `q` be the requested percentile. The value at
one-based rank `ceil(q × n / 100)` exceeds the allowed latency exactly
when fewer than that many observations meet the objective. Indeed, if
the rank is within the prefix of on-time observations, its value is
within the limit. Otherwise every observation from that rank onwards is
late. Counts from a histogram give the same answer because their prefix
sums count exactly those observations. No duration is inferred for an
empty sample.

For four independent simultaneous calls with late probability `p`, the
probability of at least one late reply is `1 − (1 − p)⁴`, by multiplying
the four on-time probabilities and taking the complement. At `p = 0.008`
this is about 3.16%. With perfectly correlated responses it would be
0.8%. The formula predicts the parent tail only if local work and other
delays stay within the bound and all four replies are required.

## Can an idle pool exhaust a database?

Yes. The database enforces its limit on open sessions. For a database
instance with limit `M`, let `O` be the set of connections pointing to
that instance, including idle ones. Opening a connection is legal only
when `|O| < M`. It adds one unique connection. Closing removes one live
connection. Reuse changes neither cardinality nor destination. Serializing
these transitions, including simultaneous opens, proves `0 ≤ |O| ≤ M`
by induction from an empty set. Returning a connection to a client pool
can leave `|O| = M` even though no query is executing.

For example, a 95% guard on a 400-session instance fires at 380 open
connections. An attempt to open connection 401 must fail even if the
guard was already reported. Monitoring the threshold and enforcing the
limit are distinct operations.

For a client pool at a stable boundary write `L` for busy sessions and
`I` for idle sessions. Their total is at most the pool size `C`. Reuse
and return move one session between the sets, keeping their sum fixed.
An ordinary open requires a free permit and no idle session. A warm open
requires `|L| + |I| < m ≤ C`. A failed open adds nothing, and retirement
only lowers the total. These cases prove the upper bound by induction,
including sessions retained during cancellation. The minimum `m` is a
target. A refusal or a retirement after the refill phase can leave fewer
than `m` sessions.

The idle and lifetime tests cover different intervals. A return resets
the idle clock. It never changes the opening tick. Therefore no sequence
of reuses can make an over-age session eligible again after its lease
ends. In particular a connection returning exactly on its lifetime limit
must retire even if its idle age is zero.

## Which lists can be reordered without changing a run?

Fix a valid model, its seed and the selected replica counts. Suppose we
move the declaration of `data` before `api` in the scene. The
[compilation rules](specification.md#from-declarations-to-a-compiled-scene)
give `api` the same ID in both files. Its rank depends only on the set
of service names. The database ID depends on the number of services
and the rank of `data` among database names. Neither changes.

The same argument applies to the ranks of local operations, connection
targets, scenarios and numeric percentile thresholds. Duplicate names
or ranks are rejected, so no tie depends on the input order. Each
journey writes its calls into the unique slot for its resolved entry.
References by alias lead to that same slot. Thus a permutation of these
declarations preserves the compiled inputs to every step of the
[replay argument](#why-should-replay-agree).

This claim concerns simulation results. A recording preserves the
original input text, so its fingerprint can change. Also, swapping
two calls in a journey changes their step numbers. The proof does
not apply to that change or to a permutation of workload streams.

## Why should replay agree?

Fix the compiled world, scenario, engine semantics, timing fit and seed.
Include the
pending event order and all deterministic random state in the world.
Equal states therefore select equal events, resolve ties identically,
consume the same draws and take the same transitions. Induction over the
ordered microsteps within one frame gives identical next frames. Induction
over frame numbers gives identical observations through any common horizon.
The conclusion requires every decision, including resource arbitration,
to use the specified order. Iterating over an unordered collection for
arbitration would violate the premise.

For a finite acyclic call graph, each attempt can only fan out along
strictly shorter remaining dependency paths. Each edge has bounded
multiplicity and each logical call has bounded retries. Induction from
the leaves gives a finite bound on the number of attempts per root. Each
attempt has finitely many timer, queue and completion transitions, and
each handoff consumes one queued entry. With finite arrivals per tick,
even zero-duration work therefore reaches a stable frame in the model.
Finite can still mean too large for a particular host.

## How many calls should reach the database?

Assume all edges are unconditional, every invocation succeeds on its
first try and the run drains. In topological order, the invocation count
at route `v` equals its own external count plus the sum of upstream counts
multiplied by their respective edge multiplicities. Each child has one
originating call, so the sum partitions the invocations without overlap.
All upstream counts are known when processing `v`. Induction on this order
therefore gives a unique count for every route, including routes reached by
several paths. This argument relies on the **journey**. A list of connected
services alone cannot supply the multiplicities.

For one root calling two routes on B, one on C and one on D, all four
calling the same database twice, the database count is eight per root.
If D also calls E once and E calls a private database twice, the total
is six service invocations and ten database operations per root. At
10,000 roots per second for 60 seconds the expected total is 9,600,000.

## How can we check the clock without trusting the latency calculation?

Choose a population, such as requests admitted to one queue. For request
`i` use the half-open lifetime `[aᵢ, dᵢ)`, where `aᵢ` is its admission
tick and `dᵢ` its departure tick. A request still present at horizon
`H` contributes only through `H`. Count `N(t)` after all transitions
at tick `t`. Counting occupied request-milliseconds by column and then by
row in the same request-by-time grid gives

$$
\sum_{t=0}^{H-1} N(t)
= \sum_{i : a_i < H} \left(\min(d_i,H) - a_i\right).
$$

Immediate completion contributes zero. Waiting and executing for three
and four milliseconds contribute seven in total. With a drained population
of `n > 0` requests, dividing by `H > 0` yields mean occupancy =
throughput × mean lifetime, using consistent time units. The finite identity
holds even during a burst. It needs no assumption of steady traffic.

## Can a retry elsewhere shift a request's latency draw?

Fix the seed, stream and request ordinal. Their [external request key](specification.md#deterministic-draws)
is a pure function of those three values. Suppose corresponding parents
have the same key. At the same step, selected copy and attempt number,
the inputs to the child-key function agree, so its outputs agree.
Induction on path length gives equal keys and hence equal draws for
network delays and directly specified local work at corresponding attempts.
For a calibrated route, also fix the timing hypothesis and the branch
positions it uses to derive a child's draw. Corresponding parent draws
then produce corresponding child draws by the same induction.
The workload rate uses a separate
function of stream and window, so an extra attempt cannot shift the next
external request's ordinal. This argument covers matching logical paths
only. A different route order can change the keys. A different admission
time can change which event applies to the same draw.

## Which deployments did we actually test?

For positive width `w`, quotient and remainder uniquely reconstruct an
integer `r = qw + d` where `0 ≤ d < w`. Repeated division in reverse
axis order therefore maps ranks bijectively to the product of the
intervals. The same proof applies to distinct endpoints, including a
singleton. In the sampled algorithm at iteration `j`, earlier selections
are strictly smaller than `j`. Inserting a fresh draw or the unused `j`
therefore increases cardinality by exactly one. After `k` iterations there
are exactly `k` distinct ranks in range. This proves cardinality without
assuming a statistically representative sample.

For the [session sums](specification.md#session-capacity-before-execution),
all client coefficients are nonnegative. Increasing a client count cannot
reduce the sum of pool ceilings. Reducing the database count cannot
increase aggregate capacity. The largest possible configured excess
`B − C` is therefore attained with all free client counts at their maxima
and the database count at its minimum. This argument applies equally to
`A − C`. Actual failures need not be monotone. A routing cursor, a pinned
session or a changed queue can shift which replica sees the next open.

## Why preserve call sites when drawing a graph?

In a forward traversal, enqueue the requested root and every target of a
visited route. By induction on path length each reachable route enters the
queue. Every queued route is reachable because enqueuing follows declared
arcs. Marking a route on its first visit makes each outgoing step appear
exactly once for that scenario, even when two parents share the route.
Grouping by the resolved connection partitions these steps. Retaining
the scenario, caller route and step index within each group preserves
their distinction. Displaying a single arrow alone would lose the
difference between two routes calling one service and one route making
a repeated call.

## Can we combine two chart buckets without changing the result?

Let `A` and `B` be adjacent, nonempty intervals of the same series.
For every duration `x`, the count in their union is `h_A(x) + h_B(x)`
because an observation belongs to exactly one half-open interval.
Cumulative counts and nearest ranks computed on this union therefore
agree with direct evaluation. Taking a mean of the two p99 values
would fail this property. If the first interval has 100 one-millisecond
responses and the second has one 500 ms response, the combined p99 is
the 100th order statistic, still 1 ms.

Sums and tick counts add. Extrema take the minimum or maximum and equal
peaks retain the earlier timestamp. The last value comes from `B`.
A full episode can cross the boundary exactly when the last sample of `A`
and the first sample of `B` are both full. Count both intervals' episodes
and subtract one in that case. These merge rules recover the corresponding
statistics on the union. Induction extends the argument to any sequence
of adjacent whole buckets. Neither a sub-bucket trace nor the order of
its intermediate samples follows from these statistics.

## Why can a resumed inspection match a direct replay?

Fix an accepted deployment, input scenario, frozen timing fit, selected
seed, rules and engine semantics.
Let `S(c)` be the state after processing all ticks strictly before `c`.
Suppose the checkpoint codec and loader preserve that state, including the
order of tied timers, identities and all accumulated reporting data.
Suppose also that observing the simulation cannot change its transitions.
At the first resumed tick the states agree by the checkpoint hypothesis.
The [determinism argument](#why-should-replay-agree) gives equal actions,
outputs and next states. Induction through tick `t` gives equal states
after `t`. The ordered sample of failures at `t` agrees as well because
both executions process that tick, even when `c = t`. Projecting the
live operations, resource owners, counters and eligible objective windows
then produces equal reports.

This proof makes the codec and observation assumptions explicit. Merely
reconstructing resource counts cannot establish them. Consider two
workers with identical queues and one expiry due on the next tick.
Omitting the expiry from one state changes who acquires the worker.
[The CLI checks](../../tests/recordings.rs) compare reports across paths
to catch such omissions within their tested scenarios.

For [one request](specification.md#checkpoint-boundary), the root ID is
the serial allocated at ingress. Allocation increases the serial even
when a slot is reused. A smaller last serial at the checkpoint therefore
places it before ingress. The same induction preserves all subsequent
launches, parent links, attempts and releases. Filtering by root keeps
their order. A later child or retry needs a live parent, so once the
root has launched and no operation in its tree remains live, the trace
is complete. A caller outcome alone cannot establish that condition
because a detached receiver may still be running.

## Can an idle replica be omitted from sustained-pressure checks?

Worker capacity is positive. At the end of settlement, a worker waiter
requires every usable worker to be occupied. A caller waiting for an
outbound pool still owns a worker on the source replica. Cancellation
of a parent removes its waiting outbound calls before settlement ends.
Consequently a replica with zero occupied workers has neither type of
waiting request. Its sustained worker and queue counters must reset to
zero. Visiting the first idle frame performs this reset. Subsequent
idle frames leave all three kinds of counters zero until admission
marks the replica for sampling again. This optimization does not apply
to open sessions, which can remain idle for many frames.

## Exact fanout summaries

Fix a compiled [eligible scenario](../architecture/execution-fidelity.md#when-the-summary-path-applies).
For `n` leaves, the reference executor counts `n+1` replicas, `n` pools,
one stream and no events. Its frame weight is therefore `2(n+1)`, the
same as two units per calendar in the fanout executor. Both apply the
same [limit](specification.md#world-and-clock) before each tick.

Let R be the ceiling of the fixed rate divided by 1,000. At most R
requests arrive in a tick. Each positive duration is at most D, so after
releases each route can hold at most RD operations including new arrivals.
The planner checks worker headroom, the total live bound and each later
pool's capacity using these bounds. There are no late events, deadlines
that can fire, retries or competing clients that could alter a completion.
The transient bound `RD(n+1) + 1` must stay below 500,000 so the
[cleanup argument](#reclaiming-a-stale-timer) still applies.

Induct on tick boundaries. Initially both executions have empty calendars.
If their live sets agree by route and release time, subtracting today's
releases gives the same free slots before arrivals. Each admission takes
one first-pool lease and every subsequent leaf succeeds. A rejected
parent fails on its first call and starts no more children. Consequently
the successful parents form the same prefix of the arrivals. Per-parent
draws give identical releases, including the last child each parent waits
for. Positive durations at most D cannot alias the current slot in a
ring of D+1 cells. This reestablishes the induction hypothesis.

Each admitted root starts `n+1` operations and each rejection starts
two. The reference count increases one at a time without decreasing,
so the first batch whose cumulative count reaches or exceeds 10 billion
contains start 10 billion. Reporting that start and the batch tick
gives the same error even if the batch would overshoot the limit.

All new roots exist before launches begin. The greatest live count
occurs after the last successful launch or during the first rejection,
when all rejected roots still exist and one failed attempt has been
allocated. Each subsequent rejection removes one root. This gives
the [transient peak formula](specification.md#exact-summary-execution).
Only an acquisition can enter saturation. With no same-tick releases
among admissions, positive admission and equality with capacity count
exactly that transition. Summing releases and histogram bins proves the
reported counts and successful order statistics. Each duration d covers
d settled frames, proving the lifetime check. The argument concerns
summaries. No frame or trace can be recovered from those counts alone.

## Reclaiming a stale timer

An operation ID contains the generation of its arena slot. Reuse changes
that generation. A callback whose required ID has ceased to exist can
never regain a matching owner within the execution bound. Stable removal
preserves the relative order of callbacks that can still change state.
Wakes without a request ID remain in the queue. The scheduler charges
the records inspected, independently of the size of the remaining queue.

For eligible fanout each live operation has at most a work event and a
deadline. Even allowing one extra launch per operation, fewer than
1.5 million live records can remain at a scan against the two-million
pending limit. Thus at least a quarter of scanned records are stale at
reclamation under pressure. A completed child can leave one stale deadline.
Charging four records per start covers those scans. This gives a
40 billion record ceiling for 10 billion starts. The general scheduler
allows more live operations and additional timer sources, so it can
exhaust this scan budget before reaching its start limit.
