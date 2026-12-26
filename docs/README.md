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
| How should I describe measured response times? | [Timing inputs](manual/scene.md#distributions), [latency curves](architecture/curves.md) and [calibration](architecture/calibration.md) |
| Which command should I run and which exit codes matter? | [CLI manual](manual/cli.md) |
| Could a different replica count break a shared dependency? | [Plan and explore deployments](manual/exploration.md) |
| Which parts of the system can I model? | [Capability inventory](reference/capabilities.md), [actor properties](reference/actors.md) and [protocol behavior](reference/protocols.md) |
| Which assumptions might change the verdict? | [Missing capabilities in priority order](engineering/priorities.md) |
| How can I see the load on one replica and the exact tick it failed? | [Recording and replay](architecture/recording.md) and [metrics](reference/metrics.md) |
| How should an agent or a frontend read the data? | [API reference](reference/api.md) and [calling rlab over standard input](reference/rpc.md) |
| How large an experiment can I run locally? | [Measured performance and workload definitions](performance/README.md) |

## Worked examples

[Calibrate a measured API](manual/scenarios.md#calibrating-measured-requests)
to see how two implementations can produce the same baseline response
time and differ under a slowdown.

Start with [Dinner rush](examples/dinner-rush.md) for a 12-hop investigation.
Watch a database slowdown occupy the shared proxy, then compare four
and five replicas at the same input rate.

The [Black Friday](examples/black-friday.md), [cascading failure](examples/cascading-failure.md)
and [tail latency](examples/tail-latency.md) examples each compare a change
with a control. Use the smaller fixtures below to isolate a single mechanism.
All use synthetic workloads. The inputs describe the assumptions behind
each result.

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

Run the commands above from the relevant fixture directory. Each of the
first three experiments offers 10,000 checkouts. Compare the
`checkout.submit` row in both runs. The cancellation control already has
search timeouts, so the overall exit code alone misses the new failure.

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
