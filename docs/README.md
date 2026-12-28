# rlab manual

Start with the three files that describe a run. The [scene](manual/scene.md)
defines the services, their replicas and the connections each replica can
open. The [scenario](manual/scenarios.md) determines how many calls each
request makes and when they arrive. The [invariants](manual/invariants.md)
define which outcomes you consider failures. The opening examples in
those three chapters form one executable model.

## Run an experiment

| Question | Where to start |
| --- | --- |
| How do I size a service from a production trace? | [Alibaba trace study](manual/trace-study.md) |
| How do I replay a failure in the browser? | [RLab Studio](manual/studio.md) |
| How should I describe measured response times? | [Timing inputs](manual/scene.md#distributions), [latency curves](architecture/curves.md) and [calibration](architecture/calibration.md) |
| Which command should I run and which exit codes matter? | [CLI manual](manual/cli.md) |
| Could a different replica count break a shared dependency? | [Plan and explore deployments](manual/exploration.md) |
| Which parts of the system can I model? | [Capability inventory](reference/capabilities.md), [actor properties](reference/actors.md) and [protocol behavior](reference/protocols.md) |
| Which assumptions might change the verdict? | [Missing capabilities in priority order](engineering/priorities.md) |
| How can I see the load on one replica and the exact tick it failed? | [Recording and replay](architecture/recording.md) and [metrics](reference/metrics.md) |
| How should an agent or a frontend read the data? | [API reference](reference/api.md) and [calling rlab over standard input](reference/rpc.md) |
| How large an experiment can I run locally? | [Measured performance and workload definitions](performance/README.md) |

## Examples

If you have measured response times, start with the
[calibration example](../examples/calibration). Its `latency_ms` values
include time spent waiting on dependencies. The [calibration guide](manual/scenarios.md#calibrating-measured-requests)
explains why several models can fit those measurements and still yield
different results during a slowdown.

The other examples specify how long each service spends processing a
request locally with `local_work_ms`. RLab simulates downstream calls
separately. When these examples use a [discrete distribution](manual/scene.md#explicit-local-work-network-delay-and-traffic),
`p100` sets the longest possible processing time.

| Example | What changes | What to check |
| --- | --- | --- |
| [Cleanup schedules](examples/cleanup-schedules.md) | A background job starts nine minutes later | Which of 360 journeys fail when the permissions database runs out of connections? |
| [Cascading failure](examples/cascading-failure.md) | Allow a second membership lookup | Can other requests still get a worker while the first attempt is running? |
| [Dinner rush](examples/dinner-rush.md) | Increase fanout in a 12-hop call graph | Can a shared proxy meet each caller's deadline when the database slows down? |
| [Black Friday](examples/black-friday.md) | Add search replicas | At what point do their connection pools leave too few database sessions for checkout? |
| [Tail latency](examples/tail-latency.md) | Increase ranking time after 32 parallel reads | Can the page miss its p99 target even if every dependency meets its own? |

### Small, reproducible checks

From the directory containing [Cargo.toml](../Cargo.toml), build a release binary and choose a fixture.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
cd tests/fixtures/scale
diff -u control.yaml scene.yaml
rlab run control.yaml scenarios.yaml invariants.yaml
rlab run scene.yaml scenarios.yaml invariants.yaml
rlab replay scene.yaml scenarios.yaml invariants.yaml --scenario sale --at 900ms
```

The proposed configuration deliberately fails. All 970 checkout calls are
rejected downstream. At 900 ms the database has no busy workers and still has
400 open sessions. To find the clients retaining those sessions, repeat the
replay with `--yaml` and inspect each search replica's `pools.catalog.idle`.
A query releases a worker when it completes. Its client can keep the session
open for reuse. This scene leaves idle expiry disabled. Set
`pool.idle_timeout_ms` on the search client and repeat the replay to
see when checkout regains access.

For the other fixtures, use the directory and scenario name in the first
column below. Pass that name to `--scenario` and choose a replay time
within that scenario. Each of the first three experiments offers 10,000
checkouts. Compare the `checkout.submit` row in both runs. In the
cancellation example, searches time out even in the control run, so the
exit code alone cannot tell you whether checkout has regressed.

| Files | How to read the result |
| --- | --- |
| [cancel](../tests/fixtures/cancel) · burst | Search gives up after 100 ms. Its cancellation takes another 100 ms to reach the catalog. At 199 ms all 1,000 catalog workers still serve searches whose callers have left. Checkout loses 500 requests. Compare with 200 ms, when the first ten workers become free. |
| [warm](../tests/fixtures/warm) · morning | Twelve reporting replicas keep 30 sessions each, even with no report traffic. At 10 ms checkout has all 40 remaining sessions. The database refuses the next connection despite having 360 free workers. Half the checkouts fail. |
| [chain](../tests/fixtures/chain) · promotion | Use `rlab run scene.yaml control.yaml invariants.yaml` for the control. Only the journey changes. Payment needs the quoted amount. Replay at 459, 460 and 500 ms. The slowdown raises the sum of the two calls to 120 ms for 2,000 checkouts with a 100 ms deadline. |
| [retry](../tests/fixtures/retry) · slowdown | The gateway can spend 12 seconds on a call whose caller waits five. Inspect 5009 ms. Changing just the downstream timeout to 1500 ms rescues checkout but the first attempt still times out. |
| [scale](../tests/fixtures/scale) · sale | Inspect 30 and 900 ms. Open and busy are different measurements. |
| [tail](../tests/fixtures/tail) · homepage | All four dependencies have a successful p99 of 5 ms. The caller waits for all four and its p99 reaches 150 ms. At 10006 ms only the slow calls are left. |
| [volume](../tests/fixtures/volume) · peak_traffic | The healthy 60-second run at 10,000 requests per second produces 9.6 million operations. There is only one scene. |

## Inside the simulator

See [how the planner selects an executor](architecture/execution-fidelity.md),
the [measurements and failure cases](performance/execution-probes.md) and
the [protocol-aware model compiler](architecture/explicit-inputs.md).

Follow [execution order](architecture/execution.md) to trace a call from
input files to an outcome. The [correctness guide](formal/correctness.md)
shows how to calculate several outcomes independently. For a precise account
of how the clock advances, read the [transition specification](formal/specification.md)
with the [proofs](formal/proofs.md) and [coverage record](formal/coverage.md).
Contributors should also read the [engineering laws](engineering/LAWS.md)
and [accepted limitations](engineering/TECHDEBT.md).
