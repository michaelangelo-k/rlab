# How to assess a result

An agent can establish that a 12-second retry budget exceeds a
five-second caller timeout from the configuration alone. To show
how that affects requests, it must also exercise a workload. The
result depends on when calls start, which resources are already
occupied and how long each attempt lasts.

When a route supplies `latency_ms`, check the [baseline fit](specification.md#inclusive-latency-calibration)
before interpreting the candidate run. A compatible schedule must
reproduce the supplied observations. Two compatible schedules may
still disagree after a change. The [deadline example](proofs.md#what-does-a-feasible-calibration-establish)
shows how measuring the time between worker admission and dispatch
can resolve that disagreement.

## Evidence you can reproduce

Run `cargo test --release --locked` from `rlab/`. The suite includes
the high-load case, which is skipped in unoptimized debug builds.

| Question | Independent check |
| --- | --- |
| Does cancellation transfer a permit to a dead waiter? | The [finite model](../../formal/pool.rs) enumerates legal transitions of a small pool. A separate [CLI regression](../../tests/formal.rs) reproduces a race between cancellation and a prerequisite reply. |
| Can work continue after its caller times out? | At 199 ms in [the burst](../../tests/fixtures/cancel), search has zero active requests and the catalog still holds 1,000 workers. At five checkouts per millisecond, 100 ms of rejection explains 500 checkout failures. The [retry test](../../tests/lifecycles.rs) checks that a late response cannot answer twice. |
| Can a lightly loaded database reject a query? | In [the warm pool case](../../tests/fixtures/warm), 400 sessions minus 12 × 30 idle sessions leaves capacity for 40 queries. Each takes 20 ms. Forty of every 80 checkouts can start. [Boundary tests](../../tests/pools.rs) exercise expiry on the exact tick the next caller needs capacity. |
| Does a dependent call wait for all its inputs? | In [the promotion](../../tests/fixtures/chain), 200 ms at ten checkouts per millisecond gives exactly 2,000 affected requests. The [small schedules](../../tests/formal.rs) also check two prerequisites, repeated calls, retry success and suppression after a failed prerequisite. |
| Can two plausible schedules fail differently? | The [calibration tests](../../tests/calibration.rs) start with the same 100 ms parent and 80 ms dependency. After the dependency slows by 20 ms, dispatching at 9 ms succeeds and dispatching at 10 ms hits the 110 ms deadline. |
| Is the latency arithmetic consistent? | Sum the live population after every tick. After drain the result must equal the sum of operation lifetimes, including time queued. FIFO and LIFO can produce different tails at the same integral. |
| Does the load multiply correctly? | The [volume test](../../tests/volume.rs) expects 600,000 external requests and 9.6 million operations. Each root invokes five downstream service routes, eight shared database reads and two private reads. |
| Can a healthy dependency SLO coexist with a failing page? | With four independent calls each slow 0.8% of the time, the probability of at least one slow response is `1 − 0.992⁴`, about 3.16%. The [test](../../tests/simulation.rs) checks the simulated fraction against that prediction. |
| Does recording change the answer? | [The benchmark](../../benches/performance/main.rs) compares each recorded run with its direct control. [The replay tests](../../tests/recordings.rs) compare the complete frame at the same tick through both paths. |
| Is a configured connection excess enough to prove a failure? | The [deployment tests](../../tests/exploration.rs) compute the ceiling separately, then compare actual database refusals at each replica count with direct runs. |
| What if a model assumption changes? | Run the control with the same scenario. Then change just the assumption in question. Keep both results. A favorable result that depends on a single uncertain assumption deserves further investigation. |

The [mathematical model](specification.md) defines a step. The
[proofs](proofs.md) give the derivations and the
[coverage record](coverage.md) states the limits of each claim.
The finite checker explores a bounded resource model. Rust conformance
is tested. Neither verification of every Rust execution nor measurement
against production infrastructure is part of this release.

Check [protocol boundaries](../reference/protocols.md) and [technical debt](../engineering/TECHDEBT.md)
before applying any result to a deployment. In particular, a set of latency
percentiles cannot establish whether slow calls coincide. Check whether the finding
survives different dependency timing assumptions. A common event can
slow several services at once. Aligned latency draws can also make
the same two dependencies slow for the same requests. These mechanisms
can lead to different patterns of queueing and expiry.
