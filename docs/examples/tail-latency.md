# How can every dependency meet its p99 while the page misses its own?

A feed service assembles a page of posts. It needs candidates from 32
partitions of a search index before it can rank them. Each partition has
six replicas holding the same candidates. The feed asks one replica of
each partition, so every page makes 32 candidate requests.

```text
                     +----------+     +--------+     +---------------+
                 +-> | 32 reads | --> | ranker | --> | 5 enrichments | --+
+-----------+    |   +----------+     +--------+     +---------------+   |
| feed.page | ---+                                                       +-> page
+-----------+    |   +------------------+                                |
                 +-> | 4 metadata calls | -------------------------------+
                     +------------------+
```

The feed service makes all 42 calls. The arrows show which results it needs
before it can send the next group. Ranking waits for every shard. Enrichments such as thumbnail lookup start
after ranking and take up to 8 ms. Four metadata calls can run alongside
the whole sequence. The [journey](../../examples/tail-latency/scenarios.yaml)
uses `after` to express which results must be ready before the next step
starts. The page returns when all required results are available.

Each of the 42 dependencies has a 25 ms p99 objective. The page has a
100 ms p99 objective. A proposed ranking model takes 18 ms instead of 10 ms.
Both ranking times fit its own budget. What happens to the page?

## Test both versions

Run from the `rlab` directory. Each version receives 10,000 page loads per
second for six seconds, with seed 42. A seven-second objective window keeps
the final downstream starts in the same window as the earlier ones.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
cd examples/tail-latency
work=$(mktemp -d)
sed '/endpoint_name: score,/s/local_work_ms: 18/local_work_ms: 10/' scene.yaml > "$work/previous.yaml"
rlab run "$work/previous.yaml" scenarios.yaml invariants.yaml
rlab run scene.yaml scenarios.yaml invariants.yaml --record "$work/feed.rlab"
```

Both versions complete all 60,000 page loads and 2,580,000 total operations.
The second run exits 1 because the page p99 reaches 104 ms. All 42
dependency checks still pass.

| Time to finish the page | Previous ranking | Proposed ranking |
| --- | ---: | ---: |
| Every shard takes 6 ms | 6 + 10 + 8 = 24 ms | 6 + 18 + 8 = 32 ms |
| At least one shard takes 78 ms | 78 + 10 + 8 = 96 ms | 78 + 18 + 8 = 104 ms |

These sums follow the order of work on a page. Each shard returns in
6 ms on 99.8% of its draws and in 78 ms otherwise. Under independent draws,
the probability that all 32 are fast is `0.998^32`. The remaining
`1 − 0.998^32`, about 6.2%, see a slow shard. That share is enough to
determine the page p99 while each shard's own p99 remains 6 ms.

## Look at requests still running after traffic stops

```sh
rlab inspect "$work/feed.rlab" --at 6035ms --json |
  jq '.[0].snapshot.requests | group_by(.route | split(".")[1]) |
      map({operation: (.[0].route | split(".")[1]), count: length})'
```

The last page began at 5,999 ms. By 6,035 ms every 32 ms page has finished.
Some pages still need shard results, others have reached ranking, and
others are waiting for enrichment. The proposed model pushes 3,688 pages
past the 100 ms goal in this run. A different seed can change that count.
If shard delays are correlated, measure their joint behavior before using
the independence estimate for capacity decisions.

## Where the example comes from

[Meta's description of Multifeed](https://engineering.fb.com/2015/03/10/production-engineering/serving-facebook-multifeed-efficiency-performance-gains-through-redesign/)
explains how an aggregator queried multiple index servers and ranked the
results. [The Tail at Scale](https://research.google/pubs/the-tail-at-scale/)
explains why rare delays can dominate a larger service. The topology,
32-way split, timings, ranking change and objectives are choices for
[this simulation](../../examples/tail-latency).
