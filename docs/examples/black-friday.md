# How much search capacity can the store add before checkout suffers?

A promotion brings more shoppers to the store. The storefront asks search to
find matching products. When someone checks out, a separate service reads
the price again. Both paths use the same PostgreSQL database.

```text
+--------------------+      +----------------+      +------------------+
| storefront.results | ---> | search.find    | ---> | catalog.find     |
+--------------------+      +----------------+      |                  |
                                                    | 400 sessions     |
                            +----------------+      |                  |
                            | checkout.quote | ---> | catalog.price    |
                            +----------------+      +------------------+
```

This is the part of the [52-service store](../../examples/black-friday)
that competes for database connections. The [workload](../../examples/black-friday/scenarios.yaml)
also covers product pages, the cart, delivery tracking, sign-in, order
history and suggestions. Across all eight journeys, offered traffic rises
from 18,000 to 40,000 requests per second at 1 s and falls back at 4 s.

Search alone goes from 6,000 to 24,000 requests per second. Increasing its
deployment ceiling from 12 to 18 replicas would spread that work across
more processes. Each process also keeps at least 20 database sessions open,
even when idle. Can the four checkout replicas still open enough connections?

## Check the connection budgets before generating traffic

Run from the `rlab` directory. Each setting gets a fresh six-second run with
the same workload. The range represents possible deployments. No autoscaler
decides when to move between them.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
cd examples/black-friday
rlab describe scene.yaml scenarios.yaml --journey buy --replicas search=12
rlab run --validate-only scene.yaml scenarios.yaml invariants.yaml --replicas search=12
rlab run --validate-only scene.yaml scenarios.yaml invariants.yaml --replicas search=13
```

Each search replica can open up to 22 sessions. Checkout has four
replicas with 34 slots each. At 12 search replicas, the combined
ceiling is exactly `12 × 22 + 4 × 34 = 400`. Adding a thirteenth
raises it to 422. The second validation exits 1 because both clients
could ask for more sessions than the database can supply. Do they?

## Test every allowed deployment

```sh
rlab explore scene.yaml scenarios.yaml invariants.yaml --vary search.replicas
```

The sweep exits 1 because some deployments fail a check. Read the number
of failed requests alongside the checks. Every run receives 174,000 requests,
including 24,000 quotes. The following rows separate two different limits.

| Search replicas | Configured ceiling | Peak open sessions | Failed quotes | What changed |
| ---: | ---: | ---: | ---: | --- |
| 12 | 400 | 360 | 0 | Existing deployment |
| 13 | 422 | 380 | 0 | Reaches the 95% utilization threshold |
| 14 | 444 | 400 | 0 | No spare connections at the peak |
| 15 | 466 | 400 | 3,000 | First rejected quotes |
| 18 | 532 | 400 | 12,000 | Two out of three peak quotes fail |

During the sale six quotes arrive every millisecond. Each holds a connection
for 20 ms, so checkout needs 120 sessions. At 15 search replicas, the
minimums reserve 300 sessions. Checkout has room for 100. Over the three
seconds of peak demand, the missing 20 sessions cost 3,000 quotes.
A different workload could reach the configured ceiling sooner. Here,
search reads last 4 ms and the warm sessions cover the demand.

## Inspect the bottleneck and test a change

Use a fresh scratch directory for the recording. The proposed deployment
exits 1 and leaves a recording to inspect.

```sh
work=$(mktemp -d)
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=18 --record "$work/sale.rlab"
rlab inspect "$work/sale.rlab" --at 1100ms --json |
  jq '.[0].snapshot.actors | {
    database: .["catalog-0"],
    idle_in_search: ([to_entries[] | select(.key | startswith("search-")) |
      .value.pools.catalog.idle] | add)
  }'
sed 's/size: 22, min_size: 20/size: 14, min_size: 12/' scene.yaml > "$work/smaller.yaml"
rlab run --validate-only "$work/smaller.yaml" scenarios.yaml invariants.yaml --replicas search=18
rlab run "$work/smaller.yaml" scenarios.yaml invariants.yaml --replicas search=18
```

At 1,100 ms only 136 database workers are busy. All 400 sessions are open.
Search keeps 264 of them idle. With 12 warm sessions per search replica,
the same 18 replicas peak at 336 open connections and every request succeeds.
The new maximum of 14 makes the combined ceiling `18 × 14 + 4 × 34 = 388`.
Lowering the minimum alone would still leave the system exposed if
search needed its full pool. The model omits connection
setup cost, so measure cold opens before changing a real pool.

## Where the example comes from

[Shopify's sale preparation](https://shopify.engineering/bfcm-readiness-2025)
inspired the peak-load rehearsal. Google's [Online Boutique](https://github.com/GoogleCloudPlatform/microservices-demo)
provides a public example of separate catalog, cart and checkout services.
We designed the topology, shared database, rates and timing for this simulation.
The 400 sessions are the usable application budget. Account separately for
[PostgreSQL reserved connections](https://www.postgresql.org/docs/current/runtime-config-connection.html)
when adapting it.
