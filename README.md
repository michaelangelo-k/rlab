# rlab

rlab tests infrastructure changes against a model of a distributed system.
It checks configuration constraints, simulates traffic and faults, and
can reconstruct the state of each replica at the point a check fails.

For example, consider increasing a search deployment from 12 to 18 replicas.
Search and checkout share a database with room for 400 connections. Every
new search replica brings its own connection pool. How much capacity does
that leave for checkout during peak traffic?

```text
[Storefront] --> [Search] ----> +----------------------+
                                | Catalog database     |
                 [Checkout] --> | 400 connections      |
                                +----------------------+
```

An agent can use rlab to test that change before deploying it. The agent
describes the services, the traffic and the checks in three YAML or JSON
files. The Rust executable runs each deployment locally with a millisecond
clock. It can save a run so you can inspect the first refused connection
without contacting a production service.

## Try it

Start in the directory containing [Cargo.toml](Cargo.toml). Build with
Rust (edition 2024) and a C compiler for bundled SQLite. The last query
uses `jq`. Run the [52-service store](examples/black-friday)
at every allowed search replica count. The validation and sweep
deliberately return exit code 1. In a script that stops on errors,
handle that status explicitly.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
cd examples/black-friday
rlab describe scene.yaml scenarios.yaml --service catalog --include-pools
rlab run scene.yaml scenarios.yaml invariants.yaml --validate-only --replicas search=13
rlab explore scene.yaml scenarios.yaml invariants.yaml --vary search.replicas
```

At 13 search replicas the combined pool limits of search and checkout
allow 422 sessions. The sweep shows when demand exceeds the 400 available.
At 14 replicas checkout still serves every quote.
**At 15, the database starts refusing checkout connections.** At 18,
12,000 of 24,000 quotes fail. To find out why, record the proposed maximum.

```sh
work=$(mktemp -d)
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=18 --record "$work/sale.rlab"
rlab series "$work/sale.rlab" --metric database.open_connections --service catalog
rlab series "$work/sale.rlab" --metric database.open_connections --service catalog --format vega-lite > "$work/connections.vl.json"
rlab inspect "$work/sale.rlab" --at 1100ms --json | jq '.[0].snapshot.actors["catalog-0"]'
```

At 1,100 ms only 136 workers are busy. All 400 connections are open.
Each search replica keeps at least 20 sessions, even when it has fewer
than 20 queries running. The [worked example](docs/examples/black-friday.md)
shows how to test a smaller warm pool at the same replica count and load.
The inputs and results are synthetic. Replace them with your own measured
service times, resource limits and objectives before drawing conclusions
about a deployment.

## What changes when you supply measured latency?

An API takes 100 ms to respond. Its only dependency takes 80 ms.
It matters whether the API spends 20 ms working before it makes the
call or starts the call immediately and does other work in parallel.
Both implementations fit the observations. If the dependency slows
by 20 ms, one implementation misses a 110 ms deadline.

The [calibration example](examples/calibration) tests both possibilities
and two intermediate cases. Start from the directory containing
`Cargo.toml`, with the release binary on your path.

```sh
cd examples/calibration
rlab run scene.yaml scenarios.yaml invariants.yaml --json
```

The [worked calculation](docs/manual/scenarios.md#calibrating-measured-requests)
shows where the deadline becomes binding and what additional timing
measurement would settle the question.

## Follow a request through a food delivery platform

The [three-minute dinner rush](docs/examples/dinner-rush.md) connects
100 services and 20 databases. A database read slows down for 30 seconds.
Four proxy replicas must handle that slower work while checkout requests
continue at 1,000 per second. The model loses 29,733 quotes. Try the
fifth replica under the same traffic and inspect the queue over time.

## Two more changes to test

| Proposed change | What happens in the simulation |
| --- | --- |
| [Retry a slow membership lookup](docs/examples/cascading-failure.md) | The extra attempt saves 348 workspace loads. The same directory must authorize posts. It loses 3,998 of them while abandoned lookups still occupy workers. |
| [Give the feed ranking service eight more milliseconds](docs/examples/tail-latency.md) | Each of 42 dependencies meets its own p99 objective. The page p99 rises from 96 to 104 ms. |

## Use it in an agent workflow

Start with the [manual](docs/README.md) and [capabilities](docs/reference/capabilities.md).
Specify the protocol at each end of a connection. Describe the order
of calls in the scenario. Put measured response times in `latency_ms`.
They include time spent waiting on downstream calls. Use
`local_work_ms` instead when you know the exclusive cost or want to
construct a synthetic experiment. See [calibration](docs/architecture/calibration.md)
and [latency curves](docs/architecture/curves.md) for the assumptions
behind a run.

Run `rlab run --validate-only --explain` with the three inputs to see configuration violations
and which [executor](docs/architecture/execution-fidelity.md) can produce
a summary. Run `plan` for ranges. Use `run` for one deployment or `explore`
for a sweep, keeping traffic and objectives fixed. Compare actual failures
separately from configured limits. Always read the coverage, failed
requests and checks that lacked evidence. A passing run covers only
the specified conditions. rlab implements subsets of HTTP/1.1 and
PostgreSQL simple queries. It has no production connectors or autoscaler.

The [command line](docs/manual/cli.md) and [local API](docs/reference/api.md)
share one implementation. The API returns graphs, time series, events and
frames. Applications can render them without accessing the recording's
private storage. See the [execution flow](docs/architecture/execution.md),
[checkpoint design](docs/architecture/recording.md), [mathematical
model](docs/formal/specification.md) and [performance measurements](docs/performance/README.md)
for the engineering details.

## License

[MIT](LICENSE)
