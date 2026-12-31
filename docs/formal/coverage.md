# Evidence for the model

The [specification](specification.md) defines the transitions. The
[arguments](proofs.md) establish consequences of those definitions. The
checks below exercise finite examples in the implementation. They cannot
establish fidelity to a deployment without observations from that deployment.

Run `cargo test --release --locked` from the RLab root. The [formal
suite](../../tests/formal.rs) also runs independently with `cargo test
--release --locked --test formal`. The [Studio controls](../manual/studio.md#verify-studio)
exercise the release engine through the browser.

## What was explored

| Question | Independent prediction and control |
| --- | --- |
| Can equivalent inputs change behavior? | [Schema tests](../../tests/schema.rs) exchange declarations and compare replay. [Pairing tests](../../tests/paired.rs) exchange labels, reorder streams and objectives and retain a regression. [Exploration tests](../../tests/exploration.rs) change the scale of a disconnected actor and check random routing. |
| Can a client infer server load? | [Execution tests](../../src/world/execution_tests.rs) inspect the distribution of outstanding requests after dispatch and reuse, then add a second caller whose observations are independent. Changing checkpoint spacing must preserve the same resource decisions. |
| Can a client release a worker it no longer owns? | [Lifecycle tests](../../tests/lifecycles.rs) overlap an abandoned call with a retry. The old reply cannot terminate the new call or release its lease. The [finite pool](../../tests/formal.rs) checks resource transfers separately from the full network. |
| Can two calls in the same millisecond behave differently? | [Clock controls](../../src/world/execution_tests.rs) vary the spacing and holding time. A response exactly at timeout is late. Moving completion one picosecond earlier reverses that result. |
| Can inclusive latency be counted twice? | A [7 ms transfer](../../tests/calibration.rs) changes an 80 ms dependency to an 87 ms call within a 100 ms response. A parent shorter than its mandatory dependency cannot yield a valid replay. |
| Can splitting a step hide contention after a prerequisite? | The [join controls](../../tests/calibration.rs) check three 10 ms reads and a 2 ms call on two workers or two leases. The 2 ms call precedes or follows both read waves. A 20 ms parent fails calibration and a 22 ms parent has one schedule. Three prerequisite calls raise the minimum to 24 ms. |
| Do saved comparisons match live comparisons? | [Recording comparisons](../../tests/comparison.rs) retain a shared one-worker limit when only one deployment needs a capacity change. They reject a protocol change under the same route ID. |
| Can changed ranks advance a launch incorrectly? | The [paired slowdown](../../tests/paired.rs) ends at 9.45 ms before the 9.502 ms launch. The [bin checks](../../src/calibration.rs) also exercise costs that exceed the shifted response at the half-cycle wrap. |
| Can a changed parent redraw its descendants? | In the [three-hop test](../../tests/paired.rs), increasing a fixed intermediary's maximum by 1 ps preserves the 1–8 ms leaf ranks. Both a shifted constant and a newly varying response must show zero leaf regressions and recoveries. |
| Can staggered draws collapse into aligned draws? | [Rank tests](../../src/calibration.rs) check half-cycle offsets, mixed copies, edited profiles and retries. The [paired median test](../../tests/paired.rs) predicts a failure at 19 ms under staggered linear ranks with either call spelling. |
| Can rounding select another window's request? | The [browser tests](../../ui/test_browser.py) trace attempts across the window end and distinguish a start 1 ps before the six-hour boundary. |
| Can equal totals hide a change? | The [paired controls](../../tests/paired.rs) join failed requests before counting new failures and recoveries. A sparse window cannot turn an already failing window or a missing observation into a pass. |
| Can replay turn missing traffic into a measured zero? | The [partial replay test](../../tests/evidence.rs) compares both frames at 500 ms and distinguishes an excluded route from an idle route across stored buckets, replayed buckets and chart output. |
| Can the UI mix two protocols? | With [one client](../../ui/test_bridge.py) sending one HTTP and one PostgreSQL call per request at 1,000/s, each held for 2 ms, the receiver has four busy workers and two PostgreSQL sessions. Each client pool has two outstanding requests. |
| Can a partial deployment selection establish safety? | [Exploration](../../tests/exploration.rs) and [capacity controls](../../tests/static_analysis.rs) compare sampled deployments with the largest excess for full pools and for warm minimums. A database's own pool can put those maxima at different replica counts. Only executed deployments contribute results. |

## A timeout that distinguishes two compatible schedules

The [calibration case](../../tests/calibration.rs) has a 100 ms parent,
an 80 ms dependency and a 110 ms timeout. A slowdown adds 20 ms to that
dependency. The compatible schedules now finish in 100, 110 and 120 ms.
The first succeeds. The other two reach the timeout. The control adds
only 9 ms and all three succeed. A single compatible timing model could
therefore conceal a regression. The study also tests a missing tail,
no successful observations and a targeted arrival gap. Targeted requests
cannot contribute to a representative frequency.

## Checking the complete recording path

The [recording controls](../../tests/recordings.rs) compare reconstructed
reports with direct execution at the same time, including calls still
draining after incoming traffic ends. Recorded metric buckets must agree
with reconstruction, including the final partial bucket. Damaged checkpoints
and mismatched inputs must be rejected. The [request tests](../../ui/test_failure_window.py)
follow separate operations within one displayed millisecond by their logical
identities and verify exact pagination across adjacent intervals.

## What could invalidate the faster path?

A capacity limit, queue, retry or network delay can change which operations
exist and when they finish. The [execution tests](../../tests/execution.rs)
check the automatic choice of executor and count 4,000 requests with three
children each as 16,000 operations. They also move two simultaneous 10 ms
slowdowns to adjacent intervals. Equal per-child distributions now cause
twice as many parent timeouts. See the [eligibility argument](../architecture/execution-fidelity.md)
for the restricted case where a summary is valid.

## Matched traffic through time

Matched deployments consume the same external traffic. Service decisions
may diverge after a change. The [paired controls](../../tests/paired.rs)
check equivalent deployments, an outage common to both and a capacity
event with an effect on only one side. The [browser checks](../../ui/test_browser.py)
select a specific run, inspect the failing operation and replay a different
traffic pattern against the same baseline. A finite set of successful runs
covers those inputs and timing models. A stronger conclusion requires a
separate proof such as a valid worker occupancy bound.

## Capability evidence

The [registry test](../../tests/inputs.rs) reads the following rows.
Each capability type has one owner row. The [inventory](../reference/capabilities.md)
enumerates the IDs covered by each type. The check verifies the inventory,
design file, specification heading and named test. It cannot certify
the argument or the fidelity of a workload. Review the counterexample
and control whenever a member of the group changes.

| Types | Design | Formal rule | Test | Observable and control |
| --- | --- | --- | --- | --- |
| paired | [Matched traffic](../architecture/paired-execution.md) | [Paired runs and evidence](specification.md#paired-runs-and-evidence) | [same_physical_race_under_every_spelling_and_file_order](../../tests/paired.rs) | Increasing image processing from 1 to 2 ms loses checkout under each of six declaration orders and an actor rename. |
| model-input protocols service database | [Declarations](../architecture/explicit-inputs.md) | [From declarations to a compiled scene](specification.md#from-declarations-to-a-compiled-scene) | [check_protocol_even_on_unused_endpoints_and_client_links](../../tests/schema.rs) | Unused incompatible receivers must fail even when live calls are valid. |
| execution | [Generating traffic](../architecture/paired-execution.md) | [Generating traffic patterns](specification.md#generating-traffic-patterns) | [overlap_changes_the_witness](../../tests/calibration.rs) | Three schedules, three patterns and eight repetitions produce 72 runs. The 20 ms slowdown separates the schedules. The 9 ms control passes. |
| distributions | [Latency profiles](../manual/scene.md) | [Measurement boundaries and ranks](specification.md#measurement-boundaries-and-ranks) | [only_inclusive_percentiles_describe_endpoint_and_operation_latency](../../tests/schema.rs) | Accept sparse maps and decimal durations for both protocols. Reject duplicate numeric ranks, inversions and alternate representations. |
| calibration | [Calibrating inclusive observations](../architecture/calibration.md) | [Inclusive latency calibration](specification.md#inclusive-latency-calibration) | [overlap_changes_the_witness](../../tests/calibration.rs) | Holding the baseline fixed, a slowdown puts two schedules on opposite sides of the caller timeout. |
| workload | [Offered traffic](../manual/scenarios.md) | [Deterministic draws](specification.md#deterministic-draws) | [retry_volume_does_not_change_the_offered_rate_draws](../../tests/inputs.rs) | More attempts must leave the external rate unchanged. |
| journeys | [Ordering](../manual/scenarios.md) | [Journeys](specification.md#journeys) | [dependency_time_is_the_longest_successful_prerequisite_path](../../tests/formal.rs) | The last concurrent prerequisite controls the next start. A failure prevents it. |
| events | [Disturbances](../manual/scenarios.md) | [World and clock](specification.md#world-and-clock) | [same_leaf_histograms_can_double_the_number_of_parent_timeouts](../../tests/execution.rs) | Move two slowdowns from the same interval to successive intervals. The same marginal delay counts produce 10 and 20 parent timeouts. |
| queues | [Dispatch](../architecture/execution.md) | [Resource transitions](specification.md#resource-transitions) | [queue_order_changes_the_tail_while_preserving_the_occupancy_integral](../../tests/formal.rs) | Switching service order can preserve total work and change the tail. |
| discovery | [Endpoint discovery](../reference/protocols.md) | [Routing and connections](specification.md#routing-and-connections) | [dns_remembers_an_empty_answer_until_exact_expiry](../../tests/simulation.rs) | Compare routing before and at DNS expiry. |
| routing | [Replica choice](../manual/scene.md) | [Routing and connections](specification.md#routing-and-connections) | [dispatch_reserves_immediately_even_on_reuse_without_reading_server_workers](../../src/world/execution_tests.rs) | The client increments outstanding requests on dispatch. Reused connections have the same accounting as new ones. |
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
| recording | [Resume](../architecture/recording.md) | [Checkpoint boundary](specification.md#checkpoint-boundary) | [resume_matches_every_output_byte_at_boundaries_during_failures_and_after_traffic_stops](../../tests/recordings.rs) | Compare direct execution with checkpoint inspection at the same instant. |
