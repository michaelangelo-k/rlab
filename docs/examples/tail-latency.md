# The slowest parallel read

The [feed](../../examples/tail-latency/scenarios.yaml) receives 10,000
requests/s for six seconds. A page depends on 32 shard reads. The
[page objective](../../examples/tail-latency/invariants.yaml) puts p99 at
100 ms and also checks availability.

For an independent calculation, suppose each shard has a one-in-a-thousand
chance of exceeding a threshold and the reads are independent. The chance
of at least one slow read is `1 − 0.999³² ≈ 3.15%`. If every slow read
happens on the same requests, it is 0.1%. These are two controls for
reasoning about dependence. Neither number is a measured page percentile.

From `examples/tail-latency` run the following.

```sh
rlab run scene.yaml scenarios.yaml invariants.yaml --json
```

Inspect the fitted schedules for the [supplied response profiles](../../examples/tail-latency/scene.yaml).
The page profile already includes the wait for its dependencies. Check
whether the explanation changes between models, then compare the page
objective with the shard and ranking objectives.
