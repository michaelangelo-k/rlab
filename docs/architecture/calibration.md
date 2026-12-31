# From response percentiles to matched experiments

A route's `latency_ms` is measured from arrival at its receiver until that receiver produces a result. It includes the admission queue and the downstream calls it joins. A caller's wait to acquire a connection and its outbound network delay belong to the caller. A timeout ends that caller's wait. It supplies no upper bound on the receiver's work.

A route can report only `latency_ms: {p89: 12.5}`. This says at least 89% of the measured responses finish by 12.5 ms. The remainder could all finish by 20 ms or as many as 11% could reach 20 ms. RLab keeps the supplied observations separate from the rest of the curve it infers. See [the quantile construction](curves.md).

## Why several explanations matter

In the [worked example](../../examples/calibration/scene.yaml), the parent takes 100 ms including an 80 ms child. With sufficient workers and an idle connection pool, three schedules agree on the measured durations.

| Parent starts the child | Parent finishes own processing | Child replies | Parent completion with a 20 ms child slowdown |
|---:|---:|---:|---:|
| 0 ms | 100 ms | 80 ms | 100 ms |
| 10 ms | 100 ms | 90 ms | 110 ms |
| 20 ms | 20 ms | 100 ms | 120 ms |

The last column describes completion without interruption. With a 110 ms timeout the second and third schedules time out. Expiry wins equality. An extra 9 ms would leave even the last schedule inside the timeout.

Dependence matters too. If each child independently has probability 0.002 of a 78 ms response and otherwise takes 6 ms, five parallel calls have slow probability `1 − 0.998⁵ ≈ 0.996%`. Six have `1 − 0.998⁶ ≈ 1.194%`. A parent that only waits on the children crosses its 6 ms p99 target on the sixth call. If all children slow together, its slow probability stays at 0.2%. The same original p99 admits both explanations.

Recovering inputs from measured outputs is an inverse problem.
[Goeva, Lam, Qian and Zhang](https://arxiv.org/abs/1605.09074) use
optimization to bound the inputs consistent with output data. RLab tests
a finite set of schedules that could explain the original measurements.
Its [rank checks](#rank-checks) are diagnostics. They assign no probabilities
to the schedules and carry none of the paper's statistical guarantees.

## Execution

```mermaid
sequenceDiagram
    participant P as Study
    participant O as Original
    participant C as Proposed
    participant R as Report
    P->>O: Verify response curves without temporary events
    O-->>P: Schedules compatible with supplied ranks
    loop Fit and traffic pattern
        P->>O: Same arrivals, timing draws and scenario events
        P->>C: Same arrivals, timing draws and scenario events
        O-->>R: Root outcomes and objective windows
        C-->>R: Root outcomes and objective windows
        R->>R: Join by request identity before summarizing
    end
```

Compile all declarations first, including disabled branches and disconnected actors. Check configuration constraints even on resources receiving no traffic. Only reachable requests require fitting. A pool can still reserve database sessions without requests.

Use the explicit original scene for comparisons. With a single deployment, calibrate that deployment and report its risks. Replica ranges do not identify a reference deployment. Removing temporary faults is appropriate for fitting. Restore them on both sides when evaluating a change.

A schedule stores elapsed time from admission until the parent can finish its own processing and until its dependencies can launch. The worker remains occupied while it waits for required replies. A child can outlive a caller after timeout. See [protocols](../reference/protocols.md).

For fixed profiles the study bounds the earliest successful completion from measured durations, transit, prerequisites, workers and lease capacity. The isolated admission hypothesis reserves this time before allocating any slack. For general profiles, execute the original system, gathering admission waits and dependency joins from individual requests, from leaves to parents. Compare the reconstructed ranks in another execution. Shared queues can change once the parent is fitted. Repeat corrections only within the study budget. Never subtract one route's p99 from another's.

The study tests immediate dispatch, dispatch halfway through the remaining slack and sequential dispatch. Mixed schedules let one parent wait while another launches early. Variable durations can use independent draws, a shared rank or offset ranks for siblings. Each retry has its own draw. Freeze compatible schedules across changed conditions. Refit neither a congested deployment nor a changed traffic pattern to conceal slower responses.

Compare both deployments under the [same traffic pattern, draws and temporary conditions](paired-execution.md). A separate set of burst tests concentrates traffic near retry boundaries. Exclude these from representative frequencies.

A changed operation's supplied measurements are an explicit change to that operation. Unchanged callers retain their inferred schedules. Missing evidence, omitted fits and exhausted work are reported. A confirmed failing window remains visible even if another window lacks observations. A removed objective has no comparable outcome.

## How a fit is constructed

Write $Q(u)$ for a receiver's inverse response curve at rank $u$.
For one completed request let $W$ be its admission wait and $J$ the elapsed
time from dispatch to its last required reply. This join includes waits
for prerequisites, pools, network transit and retries. The remaining time is

$$S = Q(u)-W-J.$$

A negative value rules out that pairing. The [inference code](../../src/calibration/fit.rs)
orders measured pairs $(W,J)$ by $W+J$ and matches them with ordered draws.
The schedule retains both members of the pair. For dispatch fraction $d$,
the first calls become eligible $\lfloor dS\rfloor$ after admission.
For $d=0$ and $d=1/2$ the parent's own completion is due after $Q(u)-W$.
For $d=1$ it is due after $S$. The actual completion must also wait for
every required reply. Consequently a changed join $J'$ can move completion
even though the parent's schedule stays fixed.

A fixed profile has equal p0 and p100 times. For a graph of fixed
profiles and fixed transit delays, RLab assumes the parent is admitted
immediately. Its own children may still compete. For $n$ copies taking
$t$ each, transit $d$, at most $w$ receiver workers and $c$ client leases,
the minimum time after prerequisites is bounded below by the larger of
$d + \lceil n/w \rceil t$ and $\lceil n/c \rceil(d+t)$. Two 8 ms calls
on one worker require at least 16 ms. A measured 10 ms parent is
incompatible. With 32 workers and 32 leases, the same calls can fit.

Group all mandatory siblings by each worker pool and client connection
pool, including calls written as separate declarations. Divide total
holding time by capacity and round up. This average alone misses partial
waves. Three 8 ms calls on two workers consume 24 worker-ms. The average
is 12 ms, but one worker must serve two calls, so the join requires at
least 16 ms. The [capacity test](../../tests/calibration.rs) checks both
ways of declaring the calls and repeats the test with two client leases.

Suppose a 2 ms call must finish before three 10 ms reads can start on
the same two workers. Their earliest start is 2 ms. The two read waves
finish at 12 and 22 ms. Including the first call when finding the start
of the reads would incorrectly admit a 20 ms parent. If three 2 ms calls
must all finish before any read starts, the reads start no earlier than
4 ms and the parent needs at least 24 ms.

The [calculation](../../src/calibration/fit.rs) runs forward through
prerequisite joins to bound each earliest start and backward through
successors to bound what remains after each reply. For each group of
$N$ mandatory calls on $b$ permits, at least one permit must serve
$\lceil N/b \rceil$ calls. Multiply by the shortest hold and take the
larger of this bound and the rounded average. Add the earliest start
and shortest mandatory continuation **from the same group**.
The [selection rule](../formal/specification.md#inferring-a-schedule)
checks groups with shared start times and groups with shared
continuations, as well as the entire resource. The isolated hypothesis
uses the maximum bound for $J$. A skippable call adds zero.
The bound excludes some impossible schedules. It cannot certify that a
particular routing, queue or retry pattern attains the bound. The comparison
executes those choices. With zero slack and no parent event in a single
deployment only one dispatch schedule remains.

For variable durations, [the study](../../src/calibration/study/prepare.rs)
tests both linear and exponential interpolation. Missing p0 initially uses
zero and can rise to the minimum observed prerequisite cost. Given a last
measurement $x$ below p100, the linear curve ends at $x$. The exponential
curve ends at $2x$, bounded between one picosecond and one day. These
choices explore uncertainty beyond the observed percentiles. A timed caller
never truncates the receiver's curve.

When both parent and child can vary, the study includes independent ranks,
a shared rank and alternating half-cycle offsets. Two IDs can share the
same low bit of a hash. Using it to pick offsets could turn a staggered
test into a second aligned test. Instead the compiler counts each variable
copy once in stable call ID and copy order. One pair receives opposite
halves whether written as two calls or two copies of one call. The same
offsets apply in replay and in the optimized fanout executor.

Reserve these positions before optional branches run. A skipped branch
cannot redraw another branch. Preserve original positions when a route
becomes fixed and assign newly variable children the next positions.
For an existing staggered model, the new offset changes only that
operation's own response. Look up admission wait and join costs with
the original rank. Use that same rank for descendants. Otherwise an
edit of 1 ps could select an entirely different wait and launch a call
at 9.445 ms instead of 9.502 ms, during a 9.44–9.45 ms slowdown.
It could also shift an unchanged 1–8 ms leaf response by 3.5 ms. The [path argument](../formal/proofs.md#why-do-staggered-siblings-see-opposite-ranks)
explains why this holds at every depth.

A subset that actually runs may cover just one half. These hypotheses
test specific dependence structures, without enumerating all subsets.
The [sibling test](../../tests/calibration.rs) uses a 10 ms parent and
two calls taking 1–8 ms. A 3.25 ms slowdown produces 48 failures of
the median objective with aligned ranks and 48 with staggered ranks
under either spelling.
Mixed dispatch schedules move one parent at a time to sequential dispatch
when multiple parents call a common actor. Each scenario uses its own original
workload and dependency graph with temporary events removed. A sibling
scenario cannot supply a missing fit. When several traffic patterns
support the same schedule, RLab combines their evidence about missing
responses and executes the schedule once per case.

A changed variable measurement branches each frozen original schedule
over linear and exponential interpolation wherever the choice affects the
curve. The model records the chosen `proposed_curve` and a distinct run ID.
An originally fixed graph can gain variable siblings or repeated calls. The
study then varies their rank dependence as well. If the original already
depended on variable draws, keep its coupling to preserve the unchanged
draws. Check each edited rank's sample requirement against successful
responses in the proposed run. A sparse measurement with too few responses
leaves that component unresolved. For example, in the [paired test](../../tests/paired.rs)
a 1 ms operation changes to p0 of 0 ms and p100 of 10 ms. With 100 requests
per second, the 3 ms p99 objective fails in all 24 linear tests and none of
the 24 exponential tests.

## Rank checks

Each graph level gets an original-deployment pass. Validate the complete
schedule on fresh draws and allow at most three corrections, each followed
by another validation. For the $n$ complete responses to one route, count
how many fall below $x-\epsilon$ and how many fall at or below
$x+\epsilon$ at every supplied measurement $x$. The tolerance $\epsilon$
is 1% of the time, capped at 1 ms, and zero on constant curves.

For a supplied fractional rank $0<p<1$ require
$n\ge\lceil1/\min(p,1-p)\rceil$. Take the nearest-rank index
$k=\lceil np\rceil$ and the diagnostic allowance
$h=\lceil3\sqrt{np(1-p)}\rceil$. Accept the rank if

$$N_{<x-\epsilon}<\min(n,k+h)
\quad\text{and}\quad
N_{\le x+\epsilon}\ge\max(1,k-h).$$

At p0 require zero responses below the lower limit. At p100 require every
response through the upper limit. The allowance borrows the binomial count
scale as a fitting heuristic. Queued requests can be correlated, so this
check supplies no confidence level.

All responses count toward the checks. The [probe](../../src/calibration.rs)
keeps ordered counters for each declared threshold and a separate bounded
sample of admission waits and joins for estimating the schedule. It retains
at most 100,000 samples per route and one million across the active graph,
then keeps up to 4,096 changes per schedule. For instance, p99.9995 needs
200,000 observations. The [rare-rank test](../../tests/evidence.rs) verifies
that result with only 100,000 retained samples and repeats it with one
observation missing.

A receiver whose caller times out may complete unseen. Count censored
observations separately from successful responses. A passing window on a
route affected by these missing responses cannot establish recovery. The
[evidence code](../../src/calibration/study/evidence.rs) propagates this
uncertainty across calls, shared actors and reserved database sessions.
An unrelated component can still exhibit a fully observed regression.
When the entire scenario has no fit, test independent components separately.
If some can be evaluated, rerun their combined workload on both sides.
`omitted_routes` names excluded components. The arrival generator skips
only their traffic. Static checks use the entire configured workload in
validation, execution and replay. A 5 ms client timeout still conflicts
with a 10 ms child timeout when the parent has no feasible timing fit.
If a changed deployment connects excluded work to an included resource,
withhold that partial comparison.

For a partial run, `scope` identifies the selected run and lists the stable
route IDs and display names excluded from its counts. Both replay paths
carry the same exclusions into a snapshot without importing later outcomes.
The [replay test](../../tests/evidence.rs) offers two independent streams
at 100 requests per second. One provides only p99.9995, which the simulation
cannot estimate from 100 responses. After 500 ms, replay and inspection
each report 51 steady arrivals on the other stream and identify the omitted
route. The [metric query](../reference/metrics.md) preserves this distinction
for stored and reconstructed buckets.

A direct request with a 10 ms timeout and a child call with a 2 ms
timeout can reach the same route. A successful direct request cannot
establish that the 2 ms timer stopped expiring if no child call started.
The [timer checks](../../tests/evidence.rs) track each external stream
and each downstream call separately. A route reports `unobserved_timers`
with their issuing identities and configured timeouts. Any observed
timeout establishes failure. Otherwise a missing timer leaves the check
undetermined for that run. If every run lacks evidence, the study reports
the gap even when no check failed.

## Reading a comparison

For each retained fit RLab runs eight repetitions of each of the
[three traffic patterns](paired-execution.md). It also takes up to eight
distinct burst spacings from either deployment's retry timeouts and
minimum or maximum delays. The `representative` array groups only the
first 24 runs per fit. It gives requests, newly failed requests, recoveries
and the range of net changes for each pattern. A missing request comparison
does not contribute zero to those counts. The `paired_repetitions` field
records how many comparisons supplied them.

The [comparison](../../src/paired.rs) joins failures by stream and ordinal.
It retains up to two million failure identities per deployment. An empty
or universal failure set can still establish the difference by arithmetic.
Otherwise a truncated set leaves the individual comparison incomplete.
Objective windows can still provide direct evidence. A failed window
matched to a passing one establishes a regression. A window that failed
twice can worsen. Separate fields retain the first examples of worsening
and recovery. Both sides use the same nominal launch windows. If the last
request in a one-second window finishes at 200 ms on one side and 201 ms
on the other, both runs still cover the same launches. A violation can
be reported as soon as the deployment drains.

[Comparing recordings](../../src/query.rs) requires the same original
schedule and the same interpolation and rank dependence choices for
changed profiles. The [recording test](../../tests/evidence.rs) selects
two runs of the same deployment, each with the same original fit and
arrivals. One passes a latency objective under exponential interpolation,
the other fails under linear interpolation. The outcomes show sensitivity
to the choice of curve. The comparison marks them incomparable and
reports no introduced or resolved violation.

The [worker bound](paired-execution.md#can-every-arrival-get-a-worker-immediately)
can establish immediate admission at an eligible pool for the selected run.

The default paired report shows the first observed regression, then
prioritizes an introduced violation and newly failed requests. Single
deployments show the first Steady repetition and prefer a schedule with
a violation. The ID in `calibration.runs[calibration.selected_run].id`
can select the same run with `--run-id`. A recording reruns that exact
schedule in the reference engine and verifies its full serialized engine
report against the selected execution before saving it. The
[recording controls](../../tests/paired.rs) check saved frames against
direct replay at multiple checkpoint intervals.

## Work limits

The planner considers up to 64 original hypotheses per scenario, including
any attempts to isolate disconnected components. It keeps up to 64 matched
models per comparison and two million schedule entries per fitted set. The
experiment shares a [limit of 384 calibration passes](../../src/calibration.rs).
A caller and its dependency can require two passes to fit their percentile
curves and four more to validate the schedule. Covering 64 such hypotheses
takes up to $64 \times (2 + 4) = 384$ passes. Deeper graphs can exhaust
the budget before every hypothesis is tested. Representative runs
advance in rounds, one repetition at a time across all patterns
and models. At most two independent cases execute concurrently and results
reduce in plan order.

The planner charges completed starts and resource visits, reserving one
rerun as large as the largest case seen for each reported configuration and
scenario. It stops dispatching when the preceding case's cost would exceed
32 billion starts or 100 billion visits, or after retaining 200,000 run
and check records for a scenario. These are scheduling thresholds. A case
already in flight can cost more than the preceding one. Individual engine
limits still apply. The report counts untested hypotheses and skipped runs.
A budget stop leaves earlier counterexamples visible and cannot produce
a passing result.
