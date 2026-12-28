# What one step of rlab means

If a connection returns at the same instant a waiter expires, should the
waiter run? This document defines the answer independently of any Rust
container or event scheduler. The [arguments](proofs.md) show which
properties follow from those definitions. The [coverage table](coverage.md)
separates the mathematical arguments, the bounded checks and the evidence
needed from the executable.

## From declarations to a compiled scene

Let `A` be the set of unique actor names. Each `a ∈ A` defines a
nonempty set of local names `O(a)`. For a service these are endpoint
names. For a PostgreSQL actor they are operation names. The pair `(a,o)`,
where `o ∈ O(a)`, identifies one operation. Each pair has a declared
protocol `P(a,o)`. The simulator accepts `http1` for service
routes and `postgres_simple` for database operations.

For each service `s`, its connections define a partial function `Cₛ`
from actor names to client policies. For every `a` in its domain and
every `o ∈ O(a)`, require `protocol(Cₛ(a)) = P(a,o)`. This holds even
for an unused connection. A journey has one service route as its entry,
with at most one journey per entry in a scenario. Each call from `s`
must refer to an existing operation `(a,o)` with `a` in the domain of
`Cₛ`. Direct ingress uses the route protocol. A journey alias gives
an alternate reference to an entry, so it consumes no additional worker.

Compile names in lexical order within the service, database, local
operation and connection target lists, with services preceding databases.
Order percentile points by numeric threshold. Preserve the supplied
order of workload streams and call steps for deterministic draws.

Each operation declares exactly one source of timing information.
`local_work_ms` supplies the local duration directly. `latency_ms`
supplies observations of an operation including its dependencies under
baseline conditions. The [calibration rule](#inclusive-latency-calibration)
must resolve those observations before a measured route can run in a
candidate scenario. Static checks use declarations alone.

## World and clock

For a fixed compiled scene and scenario, take the initial clock reading as
0. Let `S(t)` contain each replica's worker assignments, queues, session
ownership, routing and DNS state, each request's identity, dependencies,
attempt number and deadlines, pending deliveries, workload and random state,
and accumulated observations. Distinguish two replicas of the same service
even when their capacities and route definitions are equal.

Before processing tick `t`, including during drain, the executor checks
`t × W ≤ 100,000,000,000`. Each replica contributes one unit to `W` plus
one per configured connection, each input stream contributes one and
each scenario event contributes two. Exceeding this [execution limit](../architecture/execution.md#resource-limits)
aborts the run before the transition.

At each scheduler budget check require fewer than 10,000,000 live
operations and fewer than 10,000,000,000 cumulative starts. A start
allocates a root or a downstream attempt, including an attempt that
fails immediately. Completing an operation frees its live slot and
leaves the cumulative count unchanged. A failed check ends the run
without a summary.

Let `I(t)` be the external inputs for millisecond `t`. A frame is a single
transition `S(t+1) = δ(S(t), I(t))`. When inspecting time `t`, observe
the state after processing the inputs at `t`, before advancing to `t+1`.
Associating a transition with its **start** tick is what makes a 2 ms
operation started at 7 ms eligible to complete at 9 ms.

1. Apply scheduled changes over half-open intervals `[start, end)`.
2. Process expiry timers and cancellation deliveries in insertion order
   before accepting completions at the same tick. The enclosing request's
   deadline was scheduled before a child's tied deadline, so the parent
   can cancel that child first.
   At each resource, remove ineligible waiters before granting a freed
   permit. Process eligible queued tickets before admitting a newcomer.
3. Retire aged idle sessions across all pools, then replenish minima.
4. Process immediate actions from expiry, then scheduled work, in insertion
   order. Newly emitted immediate actions join the back of this queue.
   Release any waiters made eligible by a change in worker capacity. Then
   inject demand in workload order. Settle immediate actions after each
   phase. A reply can release work at its parent without adding a tick.
5. Observe transitions and the resulting frame. After the input horizon,
   drain outstanding work without creating more external requests.

The draw rank for a 64-bit value `x` is
`k = 1 + floor(x × 1,000,000 / 2⁶⁴)`. For discrete tables of work,
network delay or rate, the thresholds `pᵢ` rise strictly to 1,000,000.
Select the first value with `pᵢ ≥ k`. For example, a `local_work_ms`
table with 5 ms at p99.2 and 150 ms at p100 selects 5 ms for the
first 992,000 ranks and 150 ms for the rest. A scalar gives every rank
the same value.

Local work can also use linear interpolation between supplied bounds
p0 and p100. For adjacent knots `(a,x)` and `(b,y)` with `a < k ≤ b`,
return `x + ceil((k − a)(y − x)/(b − a))` milliseconds. The increment
is nonnegative, bounded by `y − x` and equals it at `k = b`.
Rates and network delays always use steps.

Each active workload stream samples an integer rate `r(t)` at the start
of each rate window and keeps it until the next window. Variable rates
use a draw keyed by scenario seed, stream index and window number. Thus
changing retries cannot change offered traffic. Let `z(0) = 0`
be its fractional carry in thousandths of a request. At each active tick
emit `floor((z(t) + r(t)) / 1000)` requests and retain the remainder
modulo 1000 as `z(t+1)`. The carry survives window boundaries.
Summing the update gives `1000 × emitted + final_carry = Σ r(t)` exactly.
For example, 100 requests per second produces the first request at tick
9 and the hundredth at tick 999. A stream ends without rounding up.

### Deterministic draws

The simulator gives a request a logical position within the workload.
A retry in one stream must not change the local processing draw of a
request at the same position in another stream. Resource contention can
still change when that request runs and whether it succeeds.

Let `M` be the following 64-bit mixing function. Use unsigned shifts,
bitwise XOR (`^`) and multiplication and addition modulo 2⁶⁴.

```text
x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9
x = (x ^ (x >> 27)) * 0x94d049bb133111eb
M(x_original) = x ^ (x >> 31)
```

For seed `s`, write `P(a,b) = (a << 32) | b` for 32-bit components.
For external ordinals above 2³² − 1 only, use
`P(i,n) = (1 << 63) | (i << 40) | n`. This reserves disjoint fields for
stream and position. One stream can cross this boundary while staying
below the start limit. Indices start at zero
except the attempt number and the per-pool selection count, which start
at one. A stream's ordinal counts the external requests it has submitted,
including those the system rejected. Reusing an idle session makes no
new endpoint selection.

| Quantity | Key or draw |
| --- | --- |
| Rate draw for stream i in window w | `M(s ^ (M(P(i,w)) + 1))` |
| Key of external request n on stream i | `M(s ^ M(P(i,n)))` |
| Selection draw for candidate copy j of step h on request k | `M(k ^ 2 ^ M(P(h,j)))` |
| Child key for step h, selected copy j and attempt a under parent k | `M(k ^ M(1 + (h << 40) + (j << 8) + a))` |
| Local processing, network delay and retry jitter for attempt k | `M(k ^ 1)`, `M(k ^ 3)` and `M(k ^ 4)`, respectively |
| Random selection number n by pool p on replica i of actor a | `M(M(s ^ ((a << 40) + (i << 20) + p)) + n × 0x9e3779b97f4a7c15)` |

Use the replica's index within its actor. Scaling an earlier actor
changes global positions in memory but leaves this local index unchanged.
After probabilistic selection, the selected copies are numbered densely
from zero. A copied call shares its definition with the other copies.
These keys supply draws. Collisions in a 64-bit space must never
determine ownership or cancel another operation.
The model assumes no mathematical independence of the pseudorandom draws.

## Inclusive latency calibration

A timing hypothesis specifies a curve for sparse measurements,
a dependence assumption for latency draws and a fraction of available
time to spend before dispatch. Define the baseline with the reference
deployment, its workload and call graph. Choose the lower count of
each replica range for this reference. If the sole scenario also supplies the
baseline implicitly, remove test events before fitting it. Multiple scenarios require an explicit baseline
name, and a named baseline must already be free of events. To change
a deadline in the scene, supply the original scene as `baseline_scene`.
This keeps the timing fit fixed when the candidate changes.

### Measurement boundaries and ranks

Fix a completed attempt. Let `u` be launch, `a` arrival at the
receiver, `s` admission to a worker and `f` response. The simulator
orders these ticks as `u ≤ a ≤ s ≤ f`. Define the measurement origin
`b` and the wait `W` included before processing.

| Boundary | Origin `b` | Included wait `W = s − b` |
| --- | --- | --- |
| `server`, default | `a` | Destination worker queue |
| `handler` | `s` | Zero |
| `client` | `u` | Connection acquisition, transit and destination queue |

The target measurement is `P = f − b`. In all three cases it
already includes whatever time the operation spends on required
downstream results. The difference between `client` and `server`
is the elapsed time before delivery, `a − u`.

Let `N = 1,000,000`. A scalar assigns every rank the same duration.
For a histogram of counts at exact durations, the cumulative count
`h` out of `H` covers through rank `floor(Nh/H)`. For sparse
percentiles, complete missing endpoints with `(0,F)` and `(N,T)`.
Before observing a baseline pass, use `F = 0`. During fitting, `F`
is the smallest sum of admission wait and required downstream time
in that pass's retained observations. A floor above the earliest
supplied duration rules out this fit. The floor is a modeling
assumption, since a finite sample can miss faster responses.
`T` is the smallest applicable incoming baseline timeout.
Use the external deadline for a measured entry and the corresponding
connection timeout for a dependency. A supplied duration above `T`
is inconsistent with this observation range. `T` is a limit on the
observation. Abandoned work can outlive it.

At a supplied rank return its duration exactly. Between ranks `i`
and `j` with durations `x` and `y`, let `R = N + 1` if `j = N`
and `R = N` otherwise. For `i < k < j` define

$$
w(k) = \frac{\log((R-i)/(R-k))}{\log((R-i)/(R-j))}.
$$

The exponential curve gives `x + ⌈w(k)(y − x)⌉`. The power curve
gives `⌈x × (y/x)^w(k)⌉` for positive `x` and uses the exponential
formula at zero. Linear interpolation and a direct step to `y` are
also available. The [curve implementation](../architecture/curves.md)
uses fixed-point log approximations and whole-millisecond rounding.
These formulas model the unmeasured intervals. The
[deadline bounds](proofs.md#what-can-a-few-percentiles-tell-us-about-a-deadline)
use only observations.

For a root request the timing draw is `M(key ^ 1)` using the
[mixing function](#deterministic-draws) and request key `key`. A
first attempt with independent timing uses its own such draw.
Aligned timing inherits the parent draw. Staggered timing inherits
it on even child slots and flips its high bit on odd slots. Number
the selected children from zero in declaration and copy order.
Retries use their own draws. Directly specified local work, network
time and retry backoff retain their separate keyed draws.

### Inferring a schedule

Process routes in order of increasing height above the leaves in the
baseline call graph. Initialize unfitted measurements with zero local
work and immediate dispatch. For each height with measured routes,
execute the baseline to drain through the general scheduler. Each
successful observation supplies a wait `W` and an elapsed dependency
duration `C`. If a call is made, `C` runs from initial dispatch to the
last required success. It includes connection waits, retries and all
prerequisite chains. With no calls, `C = 0`.

Pair the sorted values of `W + C` with sorted draws from the target
distribution for that route. For each pair require `P ≥ W + C`.
A negative residual rejects the hypothesis. The
[finite pairing argument](proofs.md#what-does-a-feasible-calibration-establish)
explains why this check precedes the replay.

For a residual `U = P − W − C` and a chosen `lead_percent` value
`h` from 0 to 100, set

$$
d = \lfloor h U/100 \rfloor,\quad
L = \begin{cases}
U & h = 100,\\
P-W & h < 100.
\end{cases}
$$

At 100 the local work ends at dispatch. For any smaller value,
local processing extends to the original target after allowing for
the admission wait. This distinction matters if a dependency gets
faster. With the original local duration held fixed, the sequential
schedule transfers that saving to the parent. The overlapping
schedule can still be waiting for its own processing. With the original
wait and dependency duration both schedules satisfy
`W + max(L, d + C) = P`.

The saved model retains estimates of `(W,C)` indexed by draw. If both values are always zero, a new
draw yields `L = P` and `d = floor(P × h / 100)`. The lead matters even if a required child originally took zero time. Otherwise assign each new
pair a breakpoint at the first corresponding draw. Consecutive
identical pairs share a breakpoint. Extend the first pair to draw
zero and keep only the first entry at any tied draw. Require the
target duration at the start of every interval to cover its `W+C`.
Since `P` is nondecreasing, this check implies `U ≥ 0` for all draws
in that interval, including draws absent from the sample.

When there are `n > 4,096` distinct breakpoints, keep the breakpoint
at each zero-based index `floor(i × n / 4096)` for `0 ≤ i < 4096`. The
previous retained breakpoint then applies to any omitted interval.
The bound on `U` still holds even if this changes the estimated costs.
The [acceptance check](#acceptance-and-reuse) runs after this reduction.

Each new draw samples `P` from the original fitted curve and looks up
the last breakpoint at or below the draw. Use the resulting estimates
in the schedule formula. Only `L` and `d` control the scheduler. The
actual queue wait and [journey](#journeys) run to completion under
the new conditions. For example, a dependency can actually take
100 ms even though the stored estimate used to calculate dispatch
was 80 ms. The parent must still wait for that reply or time out.

### Acceptance and reuse

Each measured route retains a deterministic reservoir of at most
`min(100,000, floor(1,000,000 / number of measured routes))`
observations per baseline pass. Track failures and censored observations separately.
A timeout can enter the fit only when the observed elapsed duration
and the duration selected by that draw both equal the observation
limit and the worker admitted the request by expiry. Record the elapsed
duration at expiry, even if work later completes. This is a censored
observation. It establishes how long the caller waited and leaves
the time to a successful reply unknown. The caller still reports a
timeout.

Re-execute the baseline with the inferred schedule. Sort
the retained durations and the target durations evaluated at those
same draws separately. The maximum absolute difference between
corresponding order statistics must be zero for scalar and histogram
inputs or at most 1 ms for sparse percentiles. One additional
hypothesis for a server-side empirical leaf with an observed queue
sets service time equal to the smallest duration in the profile. For
this deterministic service hypothesis compare order statistics directly
to the observed histogram. Fill the first `ceil(n × p)` positions through
each cumulative rank `p` with the respective bin durations. Require an
exact match. This tests whether resource contention itself explains
the measured spread.

For `n` retained observations and a supplied positive quantile fraction
`p`, let `r = ceil(np)` and `h = ceil(3√(np(1−p)))`. For `p < 1`
require `n × min(p,1−p) ≥ 1`. For target duration `x` and tolerance `ε`,
at most `r−1+h` observations may fall strictly below `x−ε` and at
least `r−h` must fall at or below `x+ε`. For `p = 1` only the upper
limit on observed durations applies. The rank band is a diagnostic
for finite draws. Shared resources and related requests preclude
a general statistical confidence claim.

Reject a fit with insufficient samples, other execution failures on
measured routes or persistent disagreement. A feedback pass can update a schedule when queueing
changes after fitting an ancestor. After at most three such adjustments,
all measured routes must pass together in one baseline execution.
Only accepted schedules may run against the candidate.

### Paired runs and evidence

Take the product of the selected curves, dependence assumptions and
dispatch schedules. Each hypothesis is fitted once using the baseline
seed. A change to a replica count or policy can reuse that fit when
the qualified route names, protocols and measurements still match.
Reject a product that exceeds 64 trials per scenario, including seeds.

When the baseline has at least two measured parents and both 0 and
100 percent lead are in the set, also try mixed schedules. Iterate
over those parents in compiled order. For each zero-lead hypothesis,
make just that parent sequential and retain zero lead elsewhere.
Stop adding schedules at the 64-trial limit. Report any omitted mixed schedules and mark coverage incomplete. This tests single-parent
changes in dispatch timing. It leaves other combinations unexamined.
Different hypotheses may produce identical schedules, for example
aligned and staggered ranks on a route with just one child in slot zero.

For each accepted hypothesis and trial seed, use that seed on both
the reference deployment and the candidate. Run each to drain with
the same frozen timing rules. The two sides can have different traffic
or infrastructure conditions. To attribute an effect to a single
change, keep the other inputs equal. A paired run on another seed tests
whether the finding depends on the draw sequence.

Let `Bᵢ` be the baseline violation keys and `Vᵢ` the candidate
violation keys for trial `i`. When the baseline has sufficient evidence,
report `Vᵢ ∖ Bᵢ` as introduced. When the candidate has sufficient evidence,
report `Bᵢ ∖ Vᵢ` as resolved. These are differences between sets of
findings. An existing key can fire more often without entering
the set of newly introduced keys.

A member of the static checks is a configuration violation. For a runtime key
`k` in the union of the `Vᵢ`, classify the finding as consistent if
`k` also belongs to their intersection. It is conditional if another
trial provides an observed pass. When all trials without a violation
lack evidence for that check, keep the witness and report insufficient
evidence for the comparison. A missing observation for an unrelated
objective does not suppress a demonstrated regression. With a longer
timeout and a baseline profile truncated at the old limit, the duration
of abandoned work remains unknown. Suppress resolution claims in that
trial until an uncensored tail is available.
Count a key once per trial regardless of how often the condition fires.
The test set is finite and has no probability weights. If no model
passes calibration, retain the static findings and report insufficient
evidence for the simulation. The empty intersection in this case
does not establish any runtime result.

The selected report and its recording represent one execution. Rank
trials lexicographically by whether a key was introduced, whether any
violation was observed, whether the candidate has incomplete
evidence, the number of failed root requests and the number of
distinct violations. Keep the first trial attaining the
largest tuple. Its frames and charts describe that witness. The
per-invariant evidence spans all trials, including findings the
selected execution might never exhibit. Use the selected timing model
and seed when resuming or inspecting the recorded execution.

## Journeys

A request receives a worker at tick `s`. Let `L` be its local duration
including any active processing event. Its local work finishes at
`s + L`. Let `d` be the delay until initial dispatch. With
`local_work_ms`, `d = 0`. With inclusive observations, the scheduler
obtains `d` from the frozen baseline fit. The worker remains occupied
during dispatch, downstream waits and local processing. A multiplier
`m` maps `(L, d)` to `(mL, md)`. Added local work `x` maps it to
`(L+x, d+floor(x × h / 100))` for the lead percentage `h`. A route
with explicit local work always dispatches immediately.

For a call with multiplicity `k`, consider `k` logical children in order.
Select each child whose one-based draw rank is at most the call
probability in parts per million. Within a route, the `after` references
form a directed acyclic graph over call steps. A step used as a
prerequisite must select every copy. The eligibility tick of step `i` is

$$
t_i = \max(\{s + d\} \cup \{f_j : j \in after(i)\}).
$$

Here `fⱼ` is the latest successful answer across all copies of step `j`,
including time waiting for any retries. If a prerequisite ultimately
fails, its dependents never start. Initial steps share the dispatch tick.
A dependent step becomes eligible at its last prerequisite reply,
without paying `d` again. An attempt timer starts at launch, even if a
pool wait delays the remote work.

For a successful invocation with required child return times `rᵢ`, its
completion time is `max({s + L} ∪ {rᵢ})`. A final child failure terminates
the parent early. When execution ends, disconnect outstanding calls. This rule
distinguishes one required result from the potentially several attempts to
obtain it. A retry gets the next attempt number and a fresh acquisition
ticket. Closing the prior attempt prevents another answer from that
attempt, even if a remote worker continues executing it.

An attempt launched at `u` with timeout `a` has deadline `D = u + a`.
When forwarding the deadline `P` visible to the caller, use
`D = min(u + a, P)`. An absent deadline denotes infinity. A receiver
sees only the deadline forwarded to it. For external requests, the entry
route sees the client deadline unless it uses `on_disconnect: continue`.

For example, A waits 2 ms for B without sending that deadline. If B
forwards a timeout of 20 ms to C, C sees the full 20 ms. Giving up
at A can still interrupt C through cancellation at B.

Pool waiting, network delay and execution consume this same budget.
During acquisition only, expire at
`min(D, u + acquisition_timeout)`. A success requires completion at
`t < D`. At equality the attempt can only fail or already be closed.

An eligible retry starts at the preceding failure time plus the configured
[backoff](proofs.md). Its new deadline is computed at the new start time.
If the parent closed during backoff, discard the launch. If granting a
permit to an earlier waiter fails and closes the new ticket's parent,
discard that ticket too. Arrival order alone cannot establish that the
ticket remains live after a handoff.

### Protocol outcomes

The configured HTTP response applies only to a successful execution.
An earlier cancellation, timeout, rejection or failed dependency keeps
its own cause. A still-connected caller treats `2xx` and `3xx` as
success. A `4xx` fails the call without retry. A `5xx` fails the attempt
and permits another attempt if the budget allows. A final failed child
causes a downstream failure in its parent. The original response class
is local to the child hop. For PostgreSQL the normal success label is
`ok` and there is no HTTP response class. The [protocol reference](../reference/protocols.md)
defines the omitted wire and application behavior.

### A caller can finish before the receiver

Each attempt has two completion times. Let `d` denote when the caller
receives a result or stops waiting, and `r` when the receiver releases
its resources. Normally `d = r`. If a deadline or parent failure ends
the wait at `d`, report that failure exactly once. Before delivery,
retire the attempt immediately. After delivery, a queued or running
receiver can remain active. Write `f` for when that receiver would
finish with no external stop, allowing for the rest of the simulation.

* With `on_disconnect: cancel`, the cancellation arrives at
  `c = d + cancel_ms`. External callers have zero delivery delay.
* With `on_disconnect: continue`, take `c = ∞`.
* A forwarded deadline sets a hard receiver deadline `h = D`. Without
  forwarding, `h = ∞`.

The receiver retires at `r = min(f, c, h)`. From `d` to `r` it keeps
its lease and any worker it holds. A queued receiver can enter service
during that interval. A late completion adds no second caller outcome.
If the worker launches its own calls before retirement, each such call
has its own disconnect policy. Effects propagate one hop at a time.

Route outcomes and latency objectives use the caller's clock. Occupancy
and `operation_ms` use the receiver's clock. Each retired detached
operation adds `r − d` to its route's `detached_ms`.

## Routing and connections

The replicas of service `v` have indices `0,…,n−1`. During an outage of
`k` replicas, the eligible set for new arrivals is `[k,n)`. External
work rotates across that set. An empty set yields unavailability.

Each caller replica has a separate connection pool per destination service.
When the caller acquires a permit, it first reuses an idle session, if
any. Select by return order, most recent for LIFO and oldest for FIFO,
independently of the order of waiting callers. The session retains its
original destination and opening tick.
Opening a new session requires a lookup. With cache lifetime `L`, a lookup
at `s` is reusable for `s ≤ t < s + L`. A stale result can select a
replica that has since become unavailable. In this case the attempt fails.
For a nonempty ordered result of size `m`, select one destination.

* Round robin uses position `cursor mod m` and increments the cursor.
* Random uses position `floor(draw × m / 2⁶⁴)`.
* Least loaded minimizes the tuple of occupied workers plus queue length,
  open sessions and replica index, in that order.

An HTTP/1.1 or PostgreSQL simple query session services at most one
operation at a time. An idle client permit alone does not guarantee a
successful open. A receiver with a session limit must also have room
for the new session. PostgreSQL enforces that limit per replica. A new session increments the destination's
open count by one. Reuse preserves it. A deadline, cancellation or
unavailable destination closes the acquired session on release, including
a late success for a disconnected caller. Other returns put the session
back in the pool, unless its lifetime is exhausted. Check availability
again at delivery, after the sampled network delay.

### Session age and minimum size

A pool of capacity `C` has target minimum `m ≤ C`. For each session
record its opening tick `b` and its latest idle tick `i`. A busy session
may exceed its lifetime while in use. Retire it on normal return if
`t − b ≥ max_lifetime_ms`. Otherwise reset only `i` to `t`.

At each maintenance phase, starting at tick zero, retire all idle sessions
whose lifetime is exhausted. Then remove oldest idle sessions while
`t − i ≥ idle_timeout_ms`. Policy `all` permits removal below `m`.
Policy `excess` stops when busy plus idle reaches `m`. An omitted lifetime
or idle timeout is infinite. After all pools have released their expired
sessions, visit pools in actor, replica and destination order. Attempt
opens until busy plus idle reaches `m` or one open fails. A failed open
increments `warm_failures` and that pool can try again next tick.
Age and idle removals increment `retired`. Closing a disconnected
session does not increment that counter.

## Resource transitions

For one resource let `P` be its fixed set of permits. A partial injection
`H` maps occupied permits to unique acquisition tickets. An ordered
sequence `Q` contains waiting tickets. An attempt can hold a worker while
waiting for a connection because each resource has a different `H` and
`Q`. A newly issued ticket is eligible to enter a particular resource once.

* **Acquire** takes one available permit. If none is free, append the
  ticket to `Q` if room remains. Otherwise close it as rejected.
* **Expire** removes tickets whose physical stop is due. A caller stopping
  its wait can leave a receiver's ticket in place until that stop.
  **Return** releases only actual holders. Expiry has priority
  when both apply. Signals for retired tickets have no effect.
* **Grant** ranks the remaining queue from oldest to newest for FIFO and
  newest to oldest for LIFO. An eligible ticket receives a permit exactly
  when its zero-based rank is smaller than the number of free permits.
  Remove recipients from the queue while preserving the order of survivors.

The [finite model](../../formal/pool.rs) assigns specific free permits in ascending
index order. The mathematical guarantees about tickets apply to any
one-to-one assignment of free permits. The model intentionally abstracts
away individual socket destinations and database admission.

## Predicates

Run the built-in checks in addition to the user's route predicates.
Group repeated violations by key within each scenario, recording their
count and earliest evidence. A single command may return at most 50,000
violation keys summed across scenarios. Check the bound after static
analysis, at frame boundaries and when combining scenario results.
Exceeding the bound makes the command incomplete. Never treat a partial
list as a successful check.

* A utilization guard at threshold `p` parts per million trips for usage
  `u` and positive capacity `c` when `u × 1,000,000 ≥ p × c`. Check
  database sessions on opening and pool permits on acquisition, including
  leases returned in the same frame. For workers and queues count
  consecutive end-of-frame samples satisfying the inequality. A guard for
  `k` ticks fires on sample `k` of each run. A shorter run resets the count.
  A queue of capacity zero has no utilization ratio.
* Compare a waiting pool's acquisition timeout with the per-attempt
  timeout. A strict excess violates the configuration rule. At runtime,
  record a deadline violation when the caller reaches expiry while waiting,
  including a response due at that precise tick.
* For route objectives, assign an attempt starting at `s` to the window
  numbered `floor(s / W)` with width `W`. The final outcome enters this
  window even if the caller learns the outcome later. The last window
  can end early at drain. Given an exclusive window end `E` and the last
  caller outcome at `t`, a violation is observable at `max(E − 1, t)`.
  Leave windows with outstanding answers unevaluated during replay.
* In each observed window let `n` count attempts and `f` count failures.
  Maximum counts compare directly to `n` or `f`. Minimum success fraction
  `p` parts per million requires `(n − f) × 1,000,000 ≥ n × p`.
  The latency objective at percentile `q` uses the one-based order
  statistic `ceil(q × (n − f) / 100)` among successful attempts.
  Insufficient eligible samples leave the objective undetermined.

### Propagated budgets at configuration time

Visit the routes reachable from workload entries in topological order.
Skip calls of probability zero. Let `Bᵢ` be the full [retry budget](proofs.md#how-long-can-retries-run)
for a copy of step `i`. Relative to the first possible dispatch, reserve

$$
w_i = \max(\{0\} \cup \{w_j + B_j : j \in after(i)\}).
$$

The nominal span of step `i` is `wᵢ + Bᵢ`. For each immediate caller
and deadline visibility setting, choose the tightest incoming budget
`p`. A span strictly greater than `p` violates the configuration rule.
When steps share a destination, test the longest unconditional and
conditional spans separately. Report each named path once. The check
uses configured timeouts and retry policies. It charges no inferred
local work or worker wait before dispatch.

For propagation, keep the distinct visible budgets and whether reaching
them requires a probabilistic call. An entry without a visible deadline
contributes infinity. For a connection with timeout `a` the caller
starts an attempt with a budget of `min(a, p)` if it forwards a visible deadline and `a`
otherwise. The receiver can forward that budget only if the connection
transmits it. Without forwarding, the caller's own timer still applies,
but the receiver sees infinity. Keep a dependent step reachable even
when its prerequisite's full reservation would exhaust the budget.
A fast prerequisite can release it earlier.

Reject a check exceeding two million units of propagation and comparison
work. The [propagation argument](proofs.md#which-budgets-need-to-reach-the-next-route)
explains when budget states can be combined.

A reservation equal to `p` fits this static inequality. A reply
arriving exactly at expiry still fails the runtime deadline check.
During execution, elapsed work, dispatch delay, network transit and
queueing all consume time. A configured excess can coexist with
successful first attempts, and a configuration that fits can still
time out.

## Deployment sets

Resolve each replica count to a positive integer before constructing a
world. A fixed count or a pin contributes one choice. An unpinned range
`[lᵢ,hᵢ]` contributes `wᵢ = hᵢ − lᵢ + 1` choices. The space therefore has
`N = ∏ wᵢ` distinct deployments, including one deployment when the list
of free dimensions is empty. The product must fit in an unsigned 64-bit
integer. Use the user's axis order when supplied and name order otherwise.

* Exhaustive exploration decodes ranks `0 … N−1`. Starting at the final
  dimension, assign `lᵢ + rank mod wᵢ`, then replace the rank with its
  integer quotient by `wᵢ`.
* Boundary exploration uses the distinct endpoints of each interval. For
  this decoding only, replace each width with `min(2,wᵢ)` and map digit
  one to `hᵢ`.
* Sampled exploration selects `k = min(N, budget)` ranks. Start with an
  empty set. For `j = N−k … N−1` draw an integer `x` in `[0,j]` from the
  grid's own seeded generator. Insert `x` if absent, else insert `j`.
  Decode the selected ranks in ascending order. Changing the grid seed
  leaves the scenario seed alone.

Reject a plan that would execute more points than its budget. The
configured size of the space includes unsampled points. Any observed
violation yields a failed result. In the absence of violations,
unexamined points, insufficient observations or incomplete executions
prevent a passing result. Passing describes the selected scenarios,
their seeds and the exact fixed deployments explored.

### Session capacity before execution

For a PostgreSQL target `d` with per-replica limit `L`, let `nᵢ` denote
replica counts. For each client `i` with a pool to `d`, let `aᵢ` and `bᵢ`
be the minimum and maximum pool sizes per replica. Then

$$
A = \sum_i n_i a_i, \qquad B = \sum_i n_i b_i, \qquad C = n_d L.
$$

`A > C` rules out fulfilling all minima simultaneously. `B > C` says
the configured ceilings exceed collective capacity. `B > L` says that
concentration on a single replica could exceed its limit. A refusal at this
limit requires an attempted open at a chosen full replica. Count observed
application refusals at the database, excluding upstream consequences
and counting warm-up failures separately.

Count each client pool once regardless of how many routes share it or
whether a workload exercises it. Signed headroom is `C − B`. The base
capacity invariant fails once per target if headroom is negative and
identifies infeasible minima when `A > C`. For independently ranged
actors, the maximum client counts and minimum database count minimize
headroom since all coefficients are nonnegative. One-replica concentration
remains conditional evidence. Placement and observed refusals are separate.

## Exact summary execution

A scene with measured latency always uses the general scheduler.
For a scenario meeting every [eligibility condition](../architecture/execution-fidelity.md#when-the-summary-path-applies),
let F be the number of leaves and D the largest duration. Initialize
each route's live count and D+1 release buckets to zero. At each tick
subtract and clear the due counts, including during drain. Of n new
requests admit the first `a = min(n, C − live₁)` where C is the first
pool size. Let `r = n − a`.

* Count `(F+1)a + 2r` starts. If the batch reaches or passes the
  [start limit](#world-and-clock), report the first forbidden start
  at this tick. Otherwise advance the root ordinal by n. Each rejection
  fails one first attempt and one parent. Neither adds work.
* For every admission draw each child duration using the same parent,
  step, copy and attempt as in the general transition. Its parent lasts
  the maximum of local work and these durations. For each such operation
  of duration d increment its live count, its successful latency bin d
  and its release bucket `(t+d) mod (D+1)`.
* Count a pool saturation when admissions are positive and that pool
  reaches its capacity. With L operations live after settlement, add L
  to occupancy and consider `L + r + 1[r>0]` for peak occupancy.
* Stop at the first settled tick covering the horizon with zero work
  remaining. Confirm that lifetime summed over completed operations
  equals the sum of settled occupancies. Summaries contain no snapshot.

## Scene graph

For each scenario take a directed multigraph whose vertices are qualified
routes and whose arcs are declared call steps. A step carries its
multiplicity, selection probability and predecessor steps. Each
arc resolves to the connection from the caller's owner to the target's
owner. A service-level graph groups these arcs by connection while keeping
their distinct sites and scenario identities. Several calls to the same
destination share a client policy. They still represent separate work.

The full view also includes configured connections with no selected
sites. Starting at a journey restricts the route graph to its forward
closure. Focusing on a service retains its incident connections in the
selected view. A dependency between steps specifies eligibility and adds no
network call. These are structural projections. Calls can remain unissued
because of conditional selection, timeouts or failed prerequisites.

## Observations over time

Let `T` be the last processed tick, including drain, and `W` the recording
bucket width in positive whole milliseconds. Bucket `j` contains ticks in
`[jW, min((j+1)W, T+1))`. The denominator for a rate is the included
duration. A 250 ms final bucket with 100 completions contributes 400
completions per second during that interval.

For a gauge `g(t)` sampled after settling the tick, retain its minimum,
maximum, last value, sum, tick count and earliest tick attaining the
maximum. Average occupancy is `sum / ticks`. Where a capacity `c(t)`
exists, define `F(t) = 1` when `c(t) > 0` and `g(t) ≥ c(t)`. Otherwise
`F(t) = 0`. Retain the sum of `F`, first such tick if any, both endpoint
flags and the number of contiguous runs of ones. Retain a common capacity
only when it is constant throughout the interval. A queue of capacity
zero has no full episode.

A permit may be acquired and returned on the same tick. For the pool and
database transitions instrumented on acquisition or opening, separately
retain the highest observed transition value and first capacity touch.
A full transition can trigger an invariant while contributing zero
milliseconds to the settled full duration. See [the metric definitions](../reference/metrics.md)
for which transitions are observed.

For a route `r` and caller-visible outcome `c`, let `N(r,c)` count outcomes
in an interval of `D` milliseconds. Report `1000 × N(r,c) / D` outcomes
per second. An attempt can start in a different bucket than its outcome.
Count a timeout when the caller gives up. Late receiver completion must
never contribute another result. Route latency histograms take successful
outcomes only. The interval for a chart is independent of the **start**
window used to evaluate a route objective.

For each histogram retain counts `h(x)` at observed integer durations
`x`. For `n = Σ h(x) > 0` and percentile `0 < p ≤ 100` the nearest-rank
value is the least `x` with cumulative count at least `ceil(p n / 100)`.
An empty population has no percentile. Coarser queries merge the counts
before computing ranks. Ratios similarly use summed numerators and
denominators.

Count a configured violation at tick zero. Count a runtime transition
violation where it occurs. Assign a user objective violation to the
earliest tick with complete evidence, `max(E−1,t)` as defined in the
[window rule](#predicates). This tick can fall in a bucket the recorder
has already written. Retain the decision separately when the run drains
and add it once to the interval containing that tick during a query.

Whole adjacent buckets can be merged using the [combination rules](proofs.md#can-we-combine-two-chart-buckets-without-changing-the-result).
For a subinterval that splits a stored bucket, reconstruct its observations
from the simulation. If the recording lacks checkpoints, reject the request.
Interpolating a peak would invent an observation.

## Checkpoint boundary

`S(c)` is the simulation state **before** tick `c`. A checkpoint at `c`
must encode everything required to determine future transitions and
reports. This includes event order, absolute deadlines, actor and pool
ownership, leases, queue order, identity counters, routing cursors,
random keys, fractional traffic, operation ordinals, active dependencies,
sustained predicates, unfinished objective windows and accumulated
statistics. The compiled inputs, selected timing hypothesis, fitted
schedules, seed, rules and simulator semantics must be the same at
restore. A checkpoint during a slowdown must retain the schedule
fitted under baseline conditions. Observation buffers used only to build
charts are outside this state.

An inspection of tick `t` selects an eligible checkpoint `c ≤ t`, or the
initial state at zero. It evaluates ticks `c` through `t` inclusive and
projects the requested frame from the resulting state. The projection
includes the ordered change sample generated **during** tick `t`.
A checkpoint at the requested tick therefore requires one transition.
For example, inspecting 2673 ms from the 2000 ms checkpoint evaluates
674 frames. It skips 2,000 frames of a direct replay. At an invalid
tick there is no frame to return.

A [request inspection](../reference/api.md#follow-a-failure) takes a
recorded failure `(tick, target, kind, operation, root)`. For a grouped
row the operation and root are those of its first member. Select the
greatest checkpoint tick `c ≤ tick` whose last allocated serial in `S(c)`
is less than `root`. Replay from `c` and retain the ordered events and
launches of that root. For each launch project the operation serial,
parent serial if present, and attempt number. Stop after the first tick
by which the root has launched and all its operations have released.
Reject missing evidence, exceeded bounds or an absent matching failure.
