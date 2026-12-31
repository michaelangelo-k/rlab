# What one step of rlab means

If a connection returns at the same instant a waiter expires, should the
waiter run? This document defines the answer independently of any Rust
container or event scheduler. The [arguments](proofs.md) show which
properties follow from those definitions. The [coverage table](coverage.md)
separates the mathematical arguments, the bounded checks and the evidence
needed from the executable.

## From declarations to a compiled scene

An actor has one stable ID. A local operation belongs to that actor and
has a unique local ID. Its qualified stable ID is the pair of those IDs.
A qualified name identifies the same operation within the source document.
Names and journey aliases resolve references and label results. Each
receiving operation declares exactly one protocol and one nonempty map
`latency_ms` of response percentiles. HTTP routes and PostgreSQL operations
can coexist on the same actor.

For actor `s` its connections define a partial function `Cₛ(d,p)` from
destination actor and protocol to client policy. The destination must
implement protocol `p`. A call to an operation on `d` must resolve to the
client for its declared protocol. A request going directly to an entry
route has no intermediate client pool. Multiple callers or multiple
steps on the same replica share the same pool for `(d,p)`.

Compile stable actor, local operation, workload stream and call IDs in
lexical order within their scopes. Resolve prerequisites to a directed
acyclic graph. Remove disabled steps after validation and combine adjacent
identical effects. The source projection can retain declared steps for
the graph. Compilation cannot turn an omitted connection, unknown
protocol or conflicting event into an executable choice.

## World and clock

The clock is a nonnegative integer count of picoseconds relative to the
start. One second is `S = 10¹²`. A frame is all work at one timestamp.
States include operation generations, parent-child links, pending answers,
queues, resource ownership, client state, events, arrival cursors, pressure
timers and summaries of earlier observations. New operation serials are
strictly increasing. Reusing an arena slot requires a new serial.

At each instant `t` apply the following steps.

1. Optionally checkpoint the pre-state. Count pressure intervals ending
   at `t`. A release at this instant cannot shorten the preceding interval.
2. Install effective disturbances on half-open intervals `[start,end)`.
   Simultaneous end and start on the same actor install only the new
   value. Lower limits do not preempt workers.
3. Process timeouts, scheduled cancellations and acquisition expiry in
   registration order. A parent registers its timeout before its children.
   Ignore retired generations and acquisition timers for tickets which
   have already left the pool queue.
4. Process due work completions. Retire due idle sessions, service due
   minimums, grant newly available workers and settle immediate reactions.
5. Process already scheduled launches and deliveries in ascending logical
   draw key order, stably on ties. Drain the FIFO of immediate actions.
   New reactions at `t` append to its tail. No positive duration is
   consumed by a zero-delay reaction.
6. Admit due external arrivals in the generated order and settle after
   each arrival. Existing eligible waiters precede newcomers.
7. Update pressure timers and gauges for changed resources and close any
   observation intervals. Advance to the least greater relevant time.
   For a jump to `u` accumulate `N(t) × (u − t)` operation-picoseconds,
   where `N(t)` counts live operations after settlement.

The next time is the earliest pending calendar entry, pool maintenance,
pressure alarm, generated arrival, requested observation or horizon.
A horizon of `H` picoseconds includes `H − 1`. Stop after settling that
instant if no live work remains, otherwise continue until the last release.
A replay through `t` stops after settlement at `t`. A request trace can
stop when its whole tree has retired. Reject an unrepresentable transition
or an exhausted [execution budget](../architecture/execution.md#resource-limits).

### Generating traffic patterns

A stream offers arrivals independently of the system's responses. Its
RPS is constant within a rate window. Maintain the unspent intensity
needed to reach the next arrival, in units of `RPS × ps`. For a window
`[a,b)` of rate `r`, the total intensity is `r × (b − a)`. If the next
threshold `z` equals or exceeds that value, subtract the window's total
and move to the next window. This also skips zero rates. Otherwise the
untransformed start is `a + floor(z / r)`. Add the next increment to `z`
after consuming the arrival. Discard any residual after the stream ends.

* **Steady** uses an initial phase in `[0,S)` and increments of `S`.
  Repetition zero has phase zero. A 2,500 RPS stream then starts every
  400 μs, including its initial start.
* **Random** uses exponential increments approximating `−S ln U` with
  deterministic interior uniform draws. The integer implementation uses
  a fixed-point logarithm and a positive increment.
* **Bursty** uses regular intensity spacing with a varying phase, then
  compresses each period into half its width. Periods of 10 or 100 ms
  may end in a truncated period at a window boundary. A targeted probe
  maps the two halves into shorter clusters separated by a retry gap
  when it fits. The map is nondecreasing and preserves the generated
  request count within each rate window.

Merge streams by adjusted time, raw time, an identity-based tie draw
and finally compiled stream index. On each receiving actor reserve only
one external arrival at a time. An accidental collision moves to the
first free picosecond at or after the raw time. A shift outside the rate
window aborts the run. Timed actions and replies retain exact ties.
The [generator](../../src/traffic.rs) requires one future arrival per
stream. Its choice of time is independent of the number of retries.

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

Let `C(k,n) = M(k + n × 0x9e3779b97f4a7c15)`, with the same wrapping
arithmetic. Use the internal repetition index `s` and the [compiled addresses](../architecture/explicit-inputs.md#addressing-a-draw)
`i` for a stream, `h` for a call and `p` for a connection.
Indices start at zero except the attempt number, which starts at one. A stream's ordinal counts the external requests it has submitted,
including those the system rejected. A random or round-robin client reuses a pinned idle
session without another endpoint selection.

| Quantity | Key or draw |
| --- | --- |
| Rate draw for stream i in window w | `C(M(s ^ i), 2w + 1)` |
| Key of external request n on stream i | `C(M(s ^ i), 2n)` |
| Selection draw for candidate copy j of step h on request k | `M(k ^ C(h, 256j))` |
| Child key for step h, selected copy j and attempt a under parent k | `M(k ^ C(h, 256j + a))` |
| Base timing, network delay and retry jitter for attempt k | `M(k ^ 1)`, `M(k ^ 3)` and `M(k ^ 4)`, respectively |
| Random endpoint or tie draw by pool p on replica r | `C(M(s ^ C(p,r)), k)` for a dispatch, using the local selection cursor in place of k for a warm open |

Use the replica's index within its actor. Scaling an earlier actor
changes global positions in memory but leaves this local index unchanged.
After probabilistic selection, each selected copy keeps its original
index across prerequisites and retries.
These keys supply draws. Collisions in a 64-bit space must never
determine ownership or cancel another operation.
The model assumes no mathematical independence of the pseudorandom draws.

## Inclusive latency calibration

### Measurement boundaries and ranks

Write `u ≤ a ≤ s ≤ f` for launch, receiver arrival, admission to a
worker and receiver completion of a successful attempt. The supplied
response measurement is `f − a`. The client observes `f − u`, including
pool wait and outbound transit. A failed or censored operation cannot
supply an uncensored response time.

A map of nondecreasing measured values defines knots on ranks
`0 … M`, `M = 10¹²`. Any representable percentile is admissible. Map a
64-bit draw `x` to `1 + floor(x M / 2⁶⁴)` using a wide product. A knot
owns its exact upper rank. Interpolate adjacent knots by a linear or
log-survival curve, rounding up to the nearest picosecond. The latter
uses `log₂(M − rank)` as its horizontal coordinate, adding one to each
survivor count in a segment ending at p100. The linear hypothesis holds
the last supplied value in an unspecified upper tail. The log-survival
hypothesis extends it toward twice that value within clock bounds.
Where p0 is missing, a lower endpoint accounts for the estimated minimum
required cost. These extensions are assumptions. They add no observations.
A map with equal p0 and p100 describes a fixed response.

### Inferring a schedule

Let `P` be a sampled inclusive duration and let `W` and `K` be estimated
worker wait and required dependency duration from the original deployment.
Require `W + K ≤ P`. Write `X = P − W − K`. For a dispatch percentage
`h`, use delay `d = floor(h X / 100)` and a processing timer
`L = P − W` if `h < 100`, else `L = X`. The latter schedule dispatches
after processing. The final join uses the actual replies. Thus an
earlier return can shorten a sequential path and a later one can extend it.

For fixed responses and fixed transit, one isolated hypothesis uses
`W = 0`. For `n` mandatory copies with duration `t`, transit `d`, receiver
workers `w` and leases `c`, take the maximum of
`d + ceil(n/w) t` and `ceil(n/c) (d+t)`. Sequential prerequisites add.
Group mandatory demands by worker pool and by lease pool. Let `r`
be a lower bound on when a job can start, `t` its minimum holding
time and `q` a lower bound on the time required after it finishes.
Workers use `(r,t) = (earliest dispatch + transit, response)`.
Leases use `(r,t) = (earliest dispatch, transit + response)`.
For a group of `N` jobs on `b` permits, counting copies separately,
the [bound](proofs.md#why-must-a-join-wait-for-these-waves) is
`min(r) + max(ceil(sum(t)/b), min(t) ceil(N/b)) + min(q)`.

Check prefixes in descending order of `(t,r,q)`, `(r,t,q)` and
`(q,t,r)`. Repeat within each equal triple, equal start and equal
continuation, respectively. Take the maximum over these groups and
resources. In topological order, use this calculation over each step's
direct prerequisites with zero continuations to bound its earliest
dispatch. In reverse order, use it over the step's direct mandatory
successors with zero initial dispatch delay to bound its continuation.
Empty joins cost zero. Use both sets of times over all calls for `K`. This is
a necessary bound on an isolated successful join. The simulator still
executes routing, waits, failures and retries.

For empirical fits process the original call DAG from leaves to parents.
Remove disturbances while fitting. At each level measure actual worker
wait and elapsed time from first dispatch to the final required child
reply. Pair increasing estimated total costs with increasing response
draws. Reject a pair exceeding the available response. Compress the
estimates into a bounded step function of draw and check the lower
boundary of each bin. Since the response curve is nondecreasing, a
feasible lower boundary prevents negative slack throughout the bin.

### Acceptance and reuse

Verify an empirical fit by running the original deployment and counting
all successful responses below and through the tolerance of each supplied
knot. A bounded deterministic sample used to infer schedules does not
limit these verification counts. At interior rank fraction `p`, require
at least `ceil(1 / min(p,1−p))` complete responses. With `n` responses
the verification rank is `k = ceil(n p)` and the rank margin is
`h = ceil(3 sqrt(n p (1−p)))`. Fewer than `min(n,k+h)` responses may
fall below tolerance. At least `max(1,k−h)` must fall through it. The
p0 and p100 endpoints are one-sided. These checks are diagnostics.
They do not assign probabilities to compatible models.

Keep compatible schedules frozen when comparing the deployments.
Bind each fit to one scenario and rebind by stable operation identity.
Check that a changed measurement can accommodate the original schedule.
Branch distinct interpolation assumptions on changed profiles and check
the minimum sample requirement on their successful completions. Generate independent,
aligned or staggered draws where applicable. For a fixed parent with
variable children, sum their declared copy counts across all active
call sites before testing for sibling dependence. Aligned initial attempts
inherit the parent's draw. For staggered attempts, number variable children
starting at one in stable call ID and copy order. Odd positions flip
the high bit of the parent draw, even positions preserve it. Reserve
positions before probabilistic selection. During comparison retain all
original positions and place newly variable calls after them. This
keeps the original coupling for corresponding unchanged siblings.
A fixed child outside that ordering inherits its parent's draw.
When rebinding an existing staggered schedule, a hop that becomes
variable uses its new offset for its own response. Use the original
inherited rank for the frozen wait and join bin and for the rank passed
to children. Persist both ranks for replay. Check each bin against the
lowest possible response at its start and at the half-cycle wrap if
present, for each applicable pairing, before execution.
Retries start a fresh path with their own draws. Rejected fits, censoring and omitted runs
remain evidence in the [study](../../src/calibration/study.rs).

### Paired runs and evidence

Use one frozen model and one generated traffic pattern on both sides.
Different workloads cannot enter the same pair. A component without a
compatible original model contributes configuration evidence only.
Components share an edge for a reachable call or a reservation of database
sessions. Omission requires separation in both deployments and drops the
same root arrivals on both sides. Configured streams retain their
identities and all participate in configuration checks and replay.
Report missing coverage independently from witnessed failures. The
selected report and its replay correspond to one executed run.
Fix the omitted route set at selection. Every frame from that run reports
the same exclusions. Restrict route series to the complement of the set
for every bucket width. Aggregate metrics count the executed traffic and
retain the exclusions alongside the result.
Two recordings require both the same original pairing identity and
equal proposed interpolation and dependence assumptions for `same_fit`.
Missing fits or different assumptions cannot yield a matched transition.

## Journeys

A receiver acquires a worker at time `s`. Its fitted schedule produces
`(L,d)`. A multiplier `m` maps this to `(mL,md)`. An added delay `x`
maps it to `(L+x, d+floor(x × h / 100))`. The worker remains occupied
during dispatch, downstream waits and processing.

For a call with multiplicity `k`, consider `k` logical children in order.
Select each child whose one-based draw rank is at most the call
probability in parts per million. Within a route, the `after` references
form a directed acyclic graph over call steps. A step used as a
prerequisite must select every copy. The eligibility time of step `i` is

$$
t_i = \max(\{s + d\} \cup \{f_j : j \in after(i)\}).
$$

Here `fⱼ` is the latest successful answer across all copies of step `j`,
including time waiting for any retries. If a prerequisite ultimately
fails, its dependents never start. Initial steps share a dispatch time.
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
any worker it holds. The client closes an abandoned HTTP connection
and releases that lease at `d`. A PostgreSQL session drains until `r`,
keeping its lease even when the caller has stopped waiting. A queued receiver can enter service
during that interval. A late completion adds no second caller outcome.
If the worker launches its own calls before retirement, each such call
has its own disconnect policy. Effects propagate one hop at a time.

Route outcomes and latency objectives use the caller's clock. Occupancy
and `operation_ms` use the receiver's clock. Each retired detached
operation adds `r − d` to its route's `detached_ms`.

## Routing and connections

An actor with `n` replicas has addresses `0,…,n−1`. An outage of `k`
replicas removes `[0,k)` from discovery. External ingress uses round
robin on the current available set. Each outbound pool caches its own
DNS answer until the specified TTL expires, including an empty answer.
With zero TTL, refresh on every lookup.

For client replica `c` and protocol `p` let `O(c,p,j)` count its
dispatched requests still awaiting an outcome at destination `j`. A
successful dispatch increments this count before transit. A visible
reply, timeout or abandonment decrements it exactly once. Idle sessions
and waiting pool tickets add nothing. Before a new dispatch, the client
can consider the endpoints with usable idle sessions, plus its DNS
answer if another session can be opened.

* Round robin and random first consume an idle session, in FIFO or LIFO
  order of return. Otherwise select from the current answer. With `n`
  candidates, use the local cursor modulo `n` or `floor(draw × n / 2⁶⁴)`.
* Least outstanding requests minimizes `(O(c,p,j), C(draw,j))` over the
  eligible set. Prefer an idle session to the chosen endpoint. Otherwise
  attempt a new open. Warm opens may use only the DNS answer.

An empty eligible set fails the operation. A new open at an unavailable
destination fails. A PostgreSQL open additionally requires a free server
session. HTTP sessions cannot consume this limit. Check availability
again on delivery after transit. A worker refusal can leave the connection
reusable. See [the protocol rules](../reference/protocols.md).

### Session age and minimum size

A pooled session stores its original opening time `b` and, when idle,
its latest return time `i`. A lifetime limit `A` requires retirement at
`b + A` when idle and on return if busy at that time. An idle timeout
`I` permits retirement at `i + I` when enabled. Excess eviction stops
when the total open count reaches the minimum. Lifetime expiry overrides
this floor. Growth exposing an already expired, protected idle session
schedules retirement at the next representable instant.

Process all due retirements before opening sessions for due minimums.
At time zero all nonzero minimums are due. A warm open failure increments
the failure counter and stops the current refill. A shortfall after
settlement schedules a retry in 1 ms. The timer belongs to the pool.
Unrelated events cannot trigger extra attempts.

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
  leases returned in the same frame. For workers and queues, a qualifying
  interval starting at `t` fires at `t + k` if it lasts at least `k`
  picoseconds. An earlier interruption cancels the alarm.
  A queue of capacity zero has no utilization ratio.
* Compare a waiting pool's acquisition timeout with the per-attempt
  timeout. A strict excess violates the configuration rule. At runtime,
  record a deadline violation when the caller reaches expiry while waiting,
  including a response due at that precise instant. For each timed input
  stream and each reachable downstream call site, track whether it launched
  an attempt. A route fails if any caller timed out. Otherwise a missing
  launch makes its timeout check undetermined. A timer never exercised
  across the study is an evidence gap. A passing stream cannot cover
  another caller's timer, even if both timeouts have the same duration.
* For route objectives, assign an attempt starting at `s` to the window
  numbered `floor(s / W)` with width `W`. The final outcome enters this
  window even if the caller learns the outcome later. The window retains
  its nominal exclusive end `E` in both deployments. With exclusive
  drain time `D` and last caller outcome `t`, a violation is observable
  at `max(min(E, D) − 1, t)`.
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
processing or worker wait before dispatch.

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
integer. Use the user's axis order when supplied and actor ID order otherwise.

* Exhaustive exploration decodes ranks `0 … N−1`. Starting at the final
  dimension, assign `lᵢ + rank mod wᵢ`, then replace the rank with its
  integer quotient by `wᵢ`.
* Boundary exploration uses the distinct endpoints of each interval. For
  this decoding only, replace each width with `min(2,wᵢ)` and map digit
  one to `hᵢ`.
* Sampled exploration selects `k = min(N, budget)` ranks. Start with an
  empty set. For `j = N−k … N−1` draw an integer `x` in `[0,j]` from the
  grid's own seeded generator. Insert `x` if absent, else insert `j`.
  Decode the selected ranks in ascending order. The grid generator is independent
  of traffic generation.

Reject a plan that would execute more points than its budget. The
configured size of the space includes unsampled points. Any observed
violation yields a failed result. In the absence of violations,
unexamined points, insufficient observations or incomplete executions
prevent a passing result. Passing describes the selected scenarios,
their traffic patterns and the exact fixed deployments explored.

### Session capacity before execution

For a PostgreSQL target `d` with per-replica limit `L`, let `nᵢ` denote
replica counts. For each client `i` with a PostgreSQL pool to `d`, let `aᵢ` and `bᵢ`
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
identifies infeasible minima when `A > C`. For replica ranges, maximize
`B − C` and `A − C` independently. Set all other clients to their upper
bounds. A server may itself own a pool to this target. For either excess,
choose the upper bound of `n_d` when its own pool coefficient (`b_d` or
`a_d` respectively, zero without a pool) exceeds `L`, otherwise the lower
bound. Use that same `n_d` for both roles. Retain the two deployments
and report the minimum violation preferentially. One-replica concentration
remains conditional evidence. Placement and observed refusals are separate.

## Exact summary execution

The [fanout summary](../../src/world/fanout.rs) requires one stream, a
single-replica HTTP star, one unconditional call per leaf, no queues,
faults, retries, transfer delay, managed sessions or window objectives.
Require a frozen schedule with immediate initial dispatch at the root.
Check strict worker, permit, clock and pending-action headroom. Fall back
to the general executor from time zero if an eligibility condition fails.

Let `w = 1 + number of leaves`. For each offered arrival at `t`, subtract
all releases through `t`. For each leaf use the general executor's draw
and fitted duration `vᵢ > 0`. Set the parent hold to
`H = max(L,v₁,…,vₙ)`. Count `w` starts, add `w` to the live count and
update its peak. Add each duration to total lifetime and its own route's
successful distribution. Schedule one release at each resulting completion
timestamp. When all holds equal the same constant `H`, schedule a
single release of weight `w` and add `wH`. Track an upper bound on
overlapping roots using the running maximum of root completion times.
The [equivalence argument](proofs.md#exact-fanout-summaries) gives the
conditions for using the resulting summary.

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

For a gauge `g` and a half-open observation interval `[a,b)`, partition
at every change into constant segments of duration `Δᵢ`. Retain the
area `Σ gᵢ Δᵢ`, elapsed duration `b − a`, extrema, last value and first
peak time. The mean is area divided by duration. For capacity `c`,
utilization is the ratio of the two areas where the denominator is
positive. Count the duration and maximal episodes where `c > 0` and
`g ≥ c`. Preserve the first and last full flags for bucket joins.

A permit granted and returned at one instant adds zero area. Transition
peaks and the first capacity touch can still capture that grant. Count
starts and outcomes at the actual event times. Combine latency histograms
by adding counts at each duration, then evaluate the requested rank.
Configuration violations belong to time zero. Runtime violations belong
to their trigger times. Objective violations use the decision time in
[Predicates](#predicates), even when their observation bucket has closed.

## Checkpoint boundary

A checkpoint at `c` records state after integrating the preceding interval
and before processing any transition at `c`. Persist all pending actions,
their tie order, resource owners, client counters, generation numbers,
timers, stream cursors, arrival reservations, evidence and accounting.
Reload with the same compiled scenario, traffic pattern, timing fit and
engine version. Replay through the requested instant inclusive. Chart
resolution and checkpoint cadence cannot enter arbitration or random draws.

For request inspection, find a checkpoint whose last allocated serial
precedes the root serial. Replay through the last release in that tree.
Include detached descendants. A case where a child finishes after the
root's timeout must still explain both times.

## Comparing traffic patterns

There is no permutation input. For each model and traffic pattern,
compare the same offered stream identities, ordinals and start times.
Let `B` and `A` be the sets of failed root identities before and after.
New failures are `A ∖ B`, recoveries are `B ∖ A`, and net failures are
`|A| − |B|`. Equal totals can hide both new failures and recoveries.
Incomplete identity retention makes the two set differences unavailable.

For saved runs, match each executable call by its owning route, call ID,
receiving route ID and receiving protocol, including its multiplicity,
probability and prerequisites. Match relevant disturbance intervals by
stable actor ID, half-open interval and effect. Merge adjacent identical
effects before comparing. Keep a worker limit equal to the local capacity
in that comparison even though the executor skips its transitions.

A regression witness requires a corresponding objective and window with
passing evidence before and failing evidence after. Keep insufficient
observations distinct from both outcomes. Identical compiled behavior
can rule out a change under the same conditions. A successful finite
study with different behavior reports no regression observed over its
covered runs. It cannot exclude a regression for every possible arrival
sequence.

For an eligible single-replica worker pool with `W` workers and fixed
positive maximum hold `h`, count external arrivals in each `(t−h,t]`
at arrival times `t`. A peak `P ≤ W` implies at least `W−P` spare workers
over this run. Exclude actors with capacity changes, incoming internal
calls, unbounded holds or dependencies. Zero-duration work can still
require an instantaneous grant. The [worker bound](../../src/paired/capacity.rs)
charges that grant conservatively.
