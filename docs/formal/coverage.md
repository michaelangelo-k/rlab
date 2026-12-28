# Evidence for the model

The [transition specification](specification.md) defines the mathematical model.
The [proofs](proofs.md) are human-readable derivations. The checks below
test finite instances and observable predictions. Calibration checks whether
the simulated baseline can reproduce supplied measurements. [Independent
validation against held-out production data and verification of the full
Rust implementation](../engineering/TECHDEBT.md) remain separate questions.

Run `cargo test --release --locked` from `rlab/`. Use
`cargo test --release --locked --test formal` to isolate the finite checks
and analytical comparison.

| Property | Argument or test | Boundary |
|---|---|---|
| Explicit protocols and stable IDs | [Argument about ordering](proofs.md#which-lists-can-be-reordered-without-changing-a-run). [Schema tests](../../tests/schema.rs) reject missing and conflicting declarations, inspect ingress and query protocols, then permute declarations and compare reports and replay frames. [Recording tests](../../tests/comparison.rs) distinguish a changed stream or call order from a reordered declaration list. | Finite examples of the [compilation rules](specification.md#from-declarations-to-a-compiled-scene) for HTTP/1 and PostgreSQL simple queries. |
| Pool capacity, disjoint ownership, queue consistency | Induction over acquire and release transitions, plus exhaustive finite exploration | Fixed permit count. Reduced worker capacity can be below current occupancy while work drains. |
| Deadline priority and stale callbacks | Terminal-state induction and all pairs of expiry and completion masks for the finite pool | The finite check models resource transfers. It excludes the protocol and retry scheduler. |
| Same-tick ordering | The [handoff regression](../../tests/formal.rs) and [boundary tests](../../tests/simulation.rs) exercise expiry, release, cancellation and prerequisite completion under the [execution phases](specification.md#world-and-clock) | The tests use the chosen order. Other action orders can give different results. |
| Finite retry count and maximum elapsed budget | Induction over sequential attempts, with capped backoff and jitter | A budget mismatch alone cannot determine a failure rate. |
| Effective caller deadline | Topological budget propagation, [tight and loose caller budgets](../../tests/inputs.rs) and [a hidden upstream deadline and a dependent call released by an early reply](../../tests/lifecycles.rs) | The runtime uses actual time left. The static check uses configured bounds. |
| At most one terminal result | Separate caller and execution state, plus a late reply overlapping its retry | Depends on fresh identities and ignoring stale callbacks. |
| Delayed cancellation | [16 cases](../../tests/formal.rs) cross two forwarding settings, two disconnect policies and four delivery delays | One query, including a tie between its completion and cancellation. |
| Prerequisites | Induction over remaining copies and dependencies, checked on 18 schedules with retries, two parallel branches and two final service times | Exercises the last successful reply and terminal failure. A reservation overrun does not imply a failed request. |
| Session lifetime and idle eviction | Induction over live session sets and 18 replay frames across six policy combinations | Two leases with fixed return times. The minimum may be missed after retirement or a refused open. |
| Database session bound | Induction over admission, reuse and close | Assumes serialized admission and correct accounting of idle sessions. |
| Repeatability and bounded immediate work | Induction over ordered transitions and finite acyclic call graphs | Assumes a fixed seed, ordering, timing fit, engine semantics and successful completion within execution limits. |
| Request-millisecond accounting | Double counting, open-age checks in the finite model and a full-drain check in the kernel | Counts a request from launch, including time waiting, whether it succeeds or fails. |
| Queueing latency | The [CLI test](../../tests/formal.rs) compares both disciplines with a single-server calculation | Fixed arrival interval, fixed service time and no loss. |
| Fanout and multiplicity | Count propagation in topological order, compared with [the executable](../../tests/volume.rs) | The exact 9.6 million count assumes unconditional calls, no failures or retries and a complete drain. |
| Built-in invariants | [Predicates](specification.md#predicates) for session, permit, worker and queue occupancy, acquisition, retry budgets and deadlines | Observing a threshold crossing cannot establish an external outage. |
| User-defined invariants | Count inequalities, rank argument and the [independent fanout example](../../tests/fixtures/tail/scenarios.yaml) | Route latency excludes failures. An independence calculation requires an explicit distribution assumption. |
| Protocol behavior, routing, sampling and configuration parsing | Specified operational rules and implementation tests | No general correspondence proof or claim about the behavior of deployed systems. |
| HTTP outcome and retries | [CLI controls](../../tests/inputs.rs) with ten calls, three attempts allowed and one response class per run. A 4xx results in ten attempts and a 5xx in thirty. | Configured classes apply only after normal work. The link's policy can differ from the policy one hop upstream. |
| Measured durations | [All-rank checks](../../src/input/timing/tests.rs) compare monotonicity, exact knots and analytically derived deadline counts for four interpolation rules. Histogram tests check conservative rounding. | The counts concern one curve on the rank grid. They do not predict the number of callers that time out under contention. |
| Baseline reconstruction | [Pairing argument](proofs.md#what-does-a-feasible-calibration-establish) and [calibration controls](../../tests/calibration.rs) compare an incompatible parent duration, serial and concurrent calls, a delayed dependency and checkpoint replay. | The [acceptance test](specification.md#acceptance-and-reuse) checks the finite sample. Several schedules may fit it. |
| Corresponding latency draws | [Logical key argument](proofs.md#can-a-retry-elsewhere-shift-a-requests-latency-draw) and [two independent streams](../../tests/inputs.rs) | Stable ordinals and call steps. Contention and the admission tick can still change observed latency. |
| Deployment sets and connection ceilings | [Product and sample arguments](proofs.md#which-deployments-did-we-actually-test), [small products](../../src/experiment/grid.rs) and [CLI comparisons](../../tests/exploration.rs) | Every rank in the selected space has a unique tuple. A partial selection leaves the other deployments untested. |
| Graph projection | [Reachability argument](proofs.md#why-preserve-call-sites-when-drawing-a-graph) and [filtered graph checks](../../tests/exploration.rs) | Configured connections can appear even when the chosen workload never uses them. |
| Sparse sustained checks | [Idle reset argument](proofs.md#can-an-idle-replica-be-omitted-from-sustained-pressure-checks) | Requires positive worker limits and owner-bound waiting tickets. Full metric recordings still observe every replica. |
| Time buckets | [Histogram and full-episode arguments](proofs.md#can-we-combine-two-chart-buckets-without-changing-the-result) and [recording checks](../../tests/recordings.rs) | Merge adjacent whole intervals for the same series. A subinterval requires reconstruction. |
| Restored frames | [Conditional induction](proofs.md#why-can-a-resumed-inspection-match-a-direct-replay), [CLI comparisons](../../tests/recordings.rs) and [session checks](../../tests/rpc.rs) | Requires equivalent initial state, a lossless checkpoint, matching input semantics and observation that cannot affect scheduling. |

## Checking the complete recording path

The [recording suite](../../tests/recordings.rs) makes the comparison
through the executable. It checks every tick of three mixed runs through
drain using checkpoint intervals of 1, 7 and 11 ms. It also checks
selected ticks of four larger fixtures, including 2,673 ms in the
retry case and the exact 500 ms deadline in the prerequisite case.
The test records the actual number of transitions. Returning a matching
document by restarting at zero would fail this check. It separately
moves a recording away from its source files and rejects damaged,
missing or misattributed data.

The [RPC checks](../../tests/rpc.rs) compare one member of a group of
ten failed checkouts with every event for that root in a detailed run.
Pricing and payment run in sequence and share the same parent. The
checks reject a sibling ID, a start event and a metrics-only recording.
In a second case, four callers compete for one database session. Its
owner times out and retries at 5 ms. The retry is refused while the
first attempt holds the session until 20 ms. Inspection must include
that final release. Moving the timeout to 64 ms with checkpoints every
millisecond requires 65 reads to reach ingress and must return an error.

These tests can catch missing state in serialization and a wrong replay
boundary. Both paths use the same transition code, so agreement alone
cannot establish that a simulated deadline represents the intended
policy. The independent calculations and reduced model below check
that different question.

## What was explored

The [checker](../../tests/formal.rs) visits every reachable state of the
[finite resource model](../../formal/pool.rs) for three ticket identities, one or two
permits, queue capacities 0 through 2, and both FIFO and LIFO. For each
state it checks all three acquire signals and all 64 pairs of expiry and
completion masks. This includes duplicate signals, stale completions and
simultaneous events. Expiry in this model means the resource must
be released. A caller timing out while its receiver retains the lease
does not yet expire the permit. A separate observer checks ownership by counting
occurrences and predicts grants by queue rank.

Across the 12 parameter choices there are 1,254 reachable configurations
and 84,018 labeled transitions. The search stops when no new state is
reachable. It checks the occupancy identity on one path to each state
extended by each input. Histories with different elapsed durations can
share a state. The proof of the identity covers arbitrary horizons.

Two negative controls challenge the observer. One offers the latest waiter
to a FIFO queue. The other grants a permit to a waiter expiring at release.
The observer must reject both and accept the transfer to the live waiter.

## What the real engine must reproduce

Give one worker ten requests, one every 2 ms, with 5 ms of processing each.
The first arrival is at 1 ms. The queue stays busy until the last departure
at 51 ms. Summed departure times minus summed arrival times give 185
request-milliseconds for either queue discipline. FIFO finishes the request
that arrived at 19 ms last. LIFO finishes the request that arrived at 3 ms
last. With ten observations the nearest-rank p99 is therefore 32 ms for FIFO
and 48 ms for LIFO. The test checks both percentiles and both independent
accounting totals returned by the executable. At the end of tick 11
the cumulative occupancy is 29 request-milliseconds for either order.
The four remaining requests contribute their elapsed times plus one
millisecond each for the observed interval `[11,12)`.

The handoff regression holds one permit and queues a second caller at
1 ms. At 2 ms the destination becomes unavailable just as another call
from the second caller becomes eligible. The first call releases its
permit. The queued call fails when granted that permit, cancelling its
sibling before acquisition. An earlier implementation granted the stale
ticket and panicked. The test also removes the outage to verify that all
three attempts still succeed under the same queue ordering.

The [combined test](../../tests/formal.rs) gives a worker two database
steps. A lookup takes 3 ms and a write needs its result. The caller
gives up at 2 ms. A cancellation would arrive at 3 ms, exactly when
the lookup could release the write. The session has a 2 ms lifetime,
so even on success the write needs another connection.

| Worker policy | At 3 ms | Total physical time |
|---|---|---|
| Cancel | Cancellation arrives first. The worker stops and the lookup cannot trigger a write. | Caller 2 + worker 3 + lookup 3 = 8 ms |
| Continue | The worker accepts the result, retires the old session and leases a new one for the write. | Caller 2 + worker 6 + lookup 3 + write 3 = 14 ms |

Both executions report exactly one timeout for the call to the worker.
The worker holds its resources for 1 ms after that timeout in the first
execution and 4 ms in the second.

## A deadline that distinguishes two compatible schedules

The [calibration example](../../examples/calibration/scenarios.yaml) sends
1,000 requests over one second. A parent responds in 100 ms including
80 ms spent waiting for one dependency. It has 20 ms of slack. With
no contention, the same observation permits the dependency to start
immediately or after 9, 10 or 20 ms. Run the baseline before adding
20 ms to the dependency. At the 110 ms deadline the first two
schedules still succeed. The last two time out. [The derivation](proofs.md#what-does-a-feasible-calibration-establish)
predicts the outcome from dispatch and expiry alone.

This checks more than reconstructing the baseline. If a candidate
could fit its parent again after the slowdown, a new fit could force
the parent back to 100 ms. The two failures would disappear.
The [executable controls](../../tests/calibration.rs) distinguish a
successful baseline, an impossible baseline, a failure after the
change and resumption at a checkpoint.

## Maintaining this evidence

When a behavior changes, revise the mathematical rule and its boundary
first. Re-evaluate the proof, choose a failing example and a nearby
control, and compare the real CLI with the independent expectation. An
unexpected state count requires an explanation of what became reachable
or unreachable before changing the recorded bounds.

## What could invalidate the faster path?

The [frame scan test](../../tests/execution.rs) keeps one request in
flight on a service with 99,999 replicas and one input stream. At tick
1,000,000 the reference executor finishes exactly at the budget. One
extra tick of service time must yield a resource error during drain.

A review of the [two executors](../architecture/execution-fidelity.md)
found that the original cleanup budget could stop a general run while
the calendar finished the same workload. The [scan bound](proofs.md#reclaiming-a-stale-timer)
now accounts for stale generations. In reduced-limit experiments, five
near-boundary pairs agreed on their summaries or failure ticks. Forced
early cleanup across 100 additional seeded scenarios preserved the
complete reports and the frames at 1,250 ms. These were one-time
experiments. The [release tests](../../tests/execution.rs) continuously
check the 2.1-million deadline regression, transient occupancy, sibling
correlation, refusal of unsupported cases, checkpoint bytes, full-scale
counts and refusal at start number ten billion.

One test sends 1,000 requests per tick to a parent with one child.
Every request starts two operations, even when the only pool slot is
busy. At 100 ms per lease, 50,000 requests succeed over 4,999,999 ticks.
That gives 9,999,998,000 starts and 10,000,000 operation-ms. One more tick
reaches 10 billion starts at tick 4,999,999 and must return only the
budget error. At 999,999 requests per second, the batch at tick 5,000,005
would overshoot. Its error must still name start 10 billion.

The [scheduler tests](../../src/world.rs) check both
exclusive limits directly on the counters and round-robin selection
across 2³². They do not allocate ten million live requests. The CLI
planner test keeps the fanout cutoff at 500,000 independently of the
general scheduler's larger limit.

A separate review enumerated reachable configuration paths for 1,024
seeded six-service graphs. All 12,970 findings agreed. The persistent
[static checks](../../tests/static_analysis.rs) exercise minimum pools,
mixed deployment corners, forwarded and hidden deadlines, delayed
cancellation, capped backoff and repeated optional calls. Neither check
establishes the joint distribution of latencies in an actual deployment.

## Capability evidence

The [registry test](../../tests/inputs.rs) reads the following rows.
Each capability type has one owner row. The [inventory](../reference/capabilities.md)
enumerates the IDs covered by each type. The check verifies the inventory,
design file, specification heading and named test. It cannot certify
the argument or the fidelity of a workload. Review the counterexample
and control whenever a member of the group changes.

| Types | Design | Formal rule | Test | Observable and control |
| --- | --- | --- | --- | --- |
| model-input protocols service database | [Declarations](../architecture/explicit-inputs.md) | [From declarations to a compiled scene](specification.md#from-declarations-to-a-compiled-scene) | [check_protocol_even_on_unused_endpoints_and_client_links](../../tests/schema.rs) | Unused incompatible receivers must fail even when live calls are valid. |
| execution | [Eligibility](../architecture/execution-fidelity.md) | [Exact summary execution](specification.md#exact-summary-execution) | [seeded_fanout_matches_for_every_output_byte_and_ordinal](../../tests/execution.rs) | Compare full summary bytes against general scheduling with and without saturation. |
| distributions | [Sampling](../manual/scene.md) | [World and clock](specification.md#world-and-clock) | [latency_interpolation_is_opt_in_for_endpoints_and_operations_only](../../tests/schema.rs) | Check local work knots and reject interpolation on rates and network delays. |
| calibration | [Calibrating inclusive observations](../architecture/calibration.md) | [Inclusive latency calibration](specification.md#inclusive-latency-calibration) | [overlap_changes_the_witness](../../tests/calibration.rs) | Holding the baseline fixed, a slowdown puts two schedules on opposite sides of the caller deadline. |
| workload | [Offered traffic](../manual/scenarios.md) | [Deterministic draws](specification.md#deterministic-draws) | [retry_volume_does_not_change_the_offered_rate_draws](../../tests/inputs.rs) | More attempts must leave the external rate unchanged. |
| journeys | [Ordering](../manual/scenarios.md) | [Journeys](specification.md#journeys) | [dependency_time_is_the_longest_successful_prerequisite_path](../../tests/formal.rs) | The last concurrent prerequisite controls the next start. A failure prevents it. |
| events | [Disturbances](../manual/scenarios.md) | [World and clock](specification.md#world-and-clock) | [same_leaf_histograms_can_double_the_number_of_parent_timeouts](../../tests/execution.rs) | Move slow calls onto alternate ticks. Failures rise from 500 to 1,000. |
| queues | [Dispatch](../architecture/execution.md) | [Resource transitions](specification.md#resource-transitions) | [queue_order_changes_the_tail_while_preserving_the_occupancy_integral](../../tests/formal.rs) | Switching service order can preserve total work and change the tail. |
| discovery | [Endpoint discovery](../reference/protocols.md) | [Routing and connections](specification.md#routing-and-connections) | [dns_remembers_an_empty_answer_until_exact_expiry](../../tests/simulation.rs) | Compare routing before and at DNS expiry. |
| routing | [Replica choice](../manual/scene.md) | [Routing and connections](specification.md#routing-and-connections) | [scaling_an_unrelated_idle_service_cannot_reseed_a_random_balancer](../../tests/exploration.rs) | A change to an unrelated service must not alter choices. |
| connection-pool idle-eviction | [Pool policy](../manual/scene.md) | [Session age and minimum size](specification.md#session-age-and-minimum-size) | [excess_protects_the_floor_all_recycles_it_and_age_is_always_hard](../../tests/pools.rs) | Compare retirement at the floor with expiry of every idle session. |
| session-reuse | [Reuse order](../manual/scene.md) | [Routing and connections](specification.md#routing-and-connections) | [reuse_orders_pinned_sessions_independently_of_waiting_requests](../../tests/pools.rs) | Change which session is reused while holding waiter order fixed. |
| cancellation | [Disconnected calls](../architecture/execution.md) | [A caller can finish before the receiver](specification.md#a-caller-can-finish-before-the-receiver) | [disconnect_delivery_at_a_prerequisite_reply_controls_the_next_lease](../../tests/formal.rs) | A tied cancellation can prevent a new lease. Continuing work allows it. |
| deadlines retry | [Budget evidence](../manual/invariants.md) | [Propagated budgets at configuration time](specification.md#propagated-budgets-at-configuration-time) | [forwarding_limits_detached_work_but_cannot_rescue_the_callers_deadline](../../tests/static_analysis.rs) | A 6 s reservation exceeds 5 s with either policy. Only one leaves 500 ms of detached work. |
| backoff jitter | [Retry policy](../manual/scene.md) | [Propagated budgets at configuration time](specification.md#propagated-budgets-at-configuration-time) | [backoff_has_a_cap_and_acquisition_and_network_are_inside_the_timer](../../tests/static_analysis.rs) | Compare the exact capped reservation and a caller one millisecond short. |
| http-response | [HTTP outcomes](../reference/protocols.md) | [Protocol outcomes](specification.md#protocol-outcomes) | [response_class_controls_retries_only_on_the_http_hop](../../tests/inputs.rs) | A server failure permits retries where client errors do not. |
| invariants | [Pool bounds](../manual/invariants.md) | [Session capacity before execution](specification.md#session-capacity-before-execution) | [overcommitted_pool_ceiling_is_distinct_from_observed_refusals](../../tests/exploration.rs) | Distinguish overcommit with and without actual refusals. |
| objectives objective-fields | [Sample size](../manual/invariants.md) | [Predicates](specification.md#predicates) | [sustained_saturation_resets_and_empty_latency_is_not_success](../../tests/simulation.rs) | Losing all successful samples must not turn a latency objective green. |
| replica-range | [Exploration](../manual/exploration.md) | [Deployment sets](specification.md#deployment-sets) | [checking_both_synchronized_corners_misses_a_mixed_deployment](../../tests/static_analysis.rs) | Maximum clients and minimum database replicas can fail when both synchronized endpoints fit. |
| interface | [Agent transport](../reference/rpc.md) | [World and clock](specification.md#world-and-clock) | [asynchronous_results_are_identical_to_synchronous_execution_and_consumed_once](../../tests/rpc.rs) | A background run returns the synchronous result once. |
| queries formats | [Series](../reference/metrics.md) | [Observations over time](specification.md#observations-over-time) | [vega_lite_charts_preserve_each_metric_and_its_series_boundaries](../../tests/recordings.rs) | Compare every chart against raw buckets without joining unlike series. |
| recording | [Resume](../architecture/recording.md) | [Checkpoint boundary](specification.md#checkpoint-boundary) | [resume_matches_every_output_byte_at_boundaries_during_failures_and_after_traffic_stops](../../tests/recordings.rs) | Compare direct execution with checkpoint inspection at the same tick. |
