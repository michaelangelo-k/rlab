# Why does checkout fail when the home page shows one more restaurant?

A food delivery app shows nearby restaurants on its home page. Each card
needs a delivery estimate, so showing nine restaurants instead of eight
adds a routing request to every page load. At dinner, the extra card costs
2,000 routing requests per second.

Checkout also needs a route. It has a shorter deadline because it still
has to calculate a final price after dispatch confirms the delivery time.
When a road speed database slows down, the shared maps proxy starts
queueing requests. Across the three-minute run **29,733 checkout quotes
fail**. All the home pages succeed.

## Which services compete for the same workers?

The [scene](../../examples/dinner-rush/scene.yaml) has 100 services,
908 service replicas and 20 PostgreSQL databases. The seven journeys
use 166 connections between components. One home page reaches 54
services and 14 databases. Its longest path has 12 calls from the
reverse proxy to a road speed read. Follow the three callers of the
maps proxy in this part of the graph.

```mermaid
flowchart LR
  home["Home page"] --> discovery --> shelf
  shelf -->|9 calls| cards
  cards --> promise --> eta --> travel
  travel -->|180 ms| maps_proxy
  quote["Checkout"] --> delivery --> dispatch
  dispatch -->|32 ms| maps_proxy
  courier["Courier"] --> navigation
  navigation -->|95 ms| maps_proxy
  maps_proxy --> router --> road_cost --> speeds --> speed_db[(speed_db)]
  router --> road_graph
  router --> closures
```

All three paths need the same kind of route. Each maps proxy replica
has 96 workers and a first-in, first-out queue. Each worker stays busy
until the reply comes back or the operation is cancelled. A deadline
includes time spent waiting for that worker.

## Calculate how much work fits

During the peak, 2,000 page loads per second generate 18,000 routes per
second. Dispatch and navigation add 1,000 each. A map worker normally
spends 8 ms on a route, including the 4 ms road speed read and four
1 ms network delays. A 12 ms increase in read time brings that to 20 ms.

| Peak demand | Routes/s | Workers needed at 8 ms | Workers needed at 20 ms |
| --- | ---: | ---: | ---: |
| Eight cards | 18,000 | 144 | 360 |
| Nine cards | 20,000 | 160 | 400 |

Four proxies supply 384 workers. A fifth raises that to 480. The table
gives the mean concurrency needed to serve every request at the stated
rate. We still need the simulation to determine which callers miss
their deadlines during the slowdown. Once calls start timing out, the
time each worker stays busy can change too.

## Reproduce the incident

Build the release binary and inspect the [workload](../../examples/dinner-rush/scenarios.yaml).
The first command in the example directory checks connection ceilings
and timeout budgets without generating requests. Both deployments pass
that static check. Each run then uses the same workload and seed.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
cd examples/dinner-rush
work=$(mktemp -d)
rlab run --validate-only scene.yaml scenarios.yaml invariants.yaml
rlab describe scene.yaml scenarios.yaml --service maps_proxy
rlab describe scene.yaml scenarios.yaml --journey edge.home --format mermaid > "$work/home.mmd"
sed '/^    name: maps_proxy$/,/^    workers:/s/replicas: 4$/replicas: 5/' scene.yaml > "$work/five.yaml"
rlab run --validate-only "$work/five.yaml" scenarios.yaml invariants.yaml
rlab run scene.yaml scenarios.yaml invariants.yaml --bucket 1s --checkpoint 10s \
  --record "$work/four.rlab" --json > "$work/four.json" || test "$?" -eq 1
rlab run "$work/five.yaml" scenarios.yaml invariants.yaml --bucket 1s --checkpoint 10s \
  --record "$work/five.rlab" --json > "$work/five.json"
rlab compare "$work/four.rlab" "$work/five.rlab" --json |
  jq '{same_workload, same_rules, quotes: .routes["edge.quote"].failures}'
```

The first run exits 1 because it violates the
[checkout objective](../../examples/dinner-rush/invariants.yaml).
The second exits 0. Both receive 1,179,000 requests, including 180,000
quotes and 117,000 page loads. The four-proxy run starts 74,024,825
operations. Five proxies start 74,704,500. Successful dispatches allow
final pricing to run, so restoring checkout adds downstream work.

| Simulated time | What changes |
| ---: | --- |
| 0 s | The app takes 3,400 external requests/s, including 200 home pages/s. |
| 60 s | Total traffic rises to 16,000/s. Home traffic reaches 2,000 pages/s. |
| 70 s | Database work on speed reads rises from 4 ms to 16 ms. |
| 100 s | Reads return to normal while demand is still at its peak. |
| 105 s | Traffic returns to the original rate. |
| 180 s | New arrivals stop. The last work finishes at 180,055 ms. |

## Trace the first failure

Use the binary to extract chart data from the four-proxy recording.
The failed outcome is counted when the caller receives it. The
availability objective groups requests by the second they started.
This difference matters during recovery.

```sh
rlab series "$work/four.rlab" --metric route.rps --route edge.quote \
  --status failed --bucket 1s --json |
  jq '.points[] | select(.count > 0) | [.start_ms,.count]'
rlab series "$work/four.rlab" --metric route.latency_ms --route maps_proxy.route \
  --from 69s --to 102s --bucket 1s --json |
  jq '.points[] | [.start_ms,.p99]'
rlab series "$work/four.rlab" --metric replica.queued --service maps_proxy \
  --from 70s --to 70300ms --bucket 10ms --json |
  jq '.points | group_by(.start_ms)[] | [.[0].start_ms,(map(.last)|add)]'
```

The last query replays from a checkpoint to measure the queue every
10 ms. By 70,259 ms there are 216 requests waiting across the four
queues. At that tick the first routing request from checkout reaches
its 32 ms deadline. Inspect all four replicas at that exact millisecond.

```sh
rlab inspect "$work/four.rlab" --at 70259ms --json |
  jq '.[0].snapshot.actors | to_entries[] | select(.key | startswith("maps_proxy-")) |
      [.key,.value.busy,.value.queued]'
```

Every worker is busy. The queue lengths are 53, 53, 55 and 55.
Checkout continues to receive 1,000 requests per second. During each
of seconds 71 through 99, all 1,000 replies fail. Home pages and
navigation can still wait long enough for replies.

| Second starting at | 69 s | 70 s | 71 s | 99 s | 100 s | 101 s |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Failed checkout replies, four proxies | 0 | 716 | 1,000 | 1,000 | 17 | 0 |
| Failed checkout replies, five proxies | 0 | 0 | 0 | 0 | 0 | 0 |

At 99 seconds the p99 of **successful** maps calls is 53 ms with four
proxies and 21 ms with five. The successful-call percentile alone
excludes checkout's timeouts. Read it alongside the failure series.
At 100 seconds the database recovers. Another 17 failures reach
callers while the earlier work drains. Checkout has recovered by
second 101, four seconds before the load drops.

## Test the ninth card separately

Keep four proxies and change only how many cards each page requests.

```sh
sed 's/count: 9$/count: 8/' scenarios.yaml > "$work/eight.yaml"
rlab run scene.yaml "$work/eight.yaml" invariants.yaml
```

With eight cards, all 1,179,000 requests succeed. The run starts
70,375,500 operations.

The [release tests](../../tests/showcases.rs) also isolate the interactions
in an eight-second version of the workload. During its two-second slowdown,
nine cards lose 1,730 quotes. Eight cards or a fifth replica prevent those
losses. Extending dispatch's maps timeout from 32 ms to 120 ms saves
checkout but loses 137 courier requests. The queue now has room to grow
past navigation's 95 ms budget before dispatch gives up.

## Where the example comes from

The architecture draws on DoorDash's descriptions of [store discovery](https://careersatdoordash.com/blog/taming-content-discovery-scaling-challenges-with-hexagons-and-elasticsearch/),
[delivery estimates](https://careersatdoordash.com/blog/improving-etas-with-multi-task-models-deep-learning-and-probabilistic-forecasts/)
and [checkout pricing](https://careersatdoordash.com/blog/rebuilding-our-pricing-framework/),
and Uber's description of [routing with measured road speeds](https://www.uber.com/gb/en/blog/deepeta-how-uber-predicts-arrival-times/).
We chose the graph, resource limits, traffic, timing and slowdown. Before
using these results to inform a deployment, measure how many independent
routing calls a page generates, how each proxy admits those calls, and
how long it holds each worker during slow reads. Compare against a
separate peak period. A failed quote counts a request, and one customer
may request several quotes.
