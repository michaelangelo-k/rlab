# Checking a billion starts against the reference executor

One request to the root launches a call to each of 100 distinct HTTP
services. One million root requests per simulated second for ten seconds
produce 10 million parent requests. With no rejections this would start
1.01 billion operations. The first pool has 1,600 connections. Each
other pool has 8,000. The leaves take 1, 2, 3 or 4 ms with probabilities
0.50, 0.40, 0.09 and 0.01. The root spends 1 ms on local work. Seed 42
selects the same durations in both executors.

## Full report comparison

In an earlier comparison on the Apple M4 Mac mini, the reference
executor took 474.28 s for one release CLI run. The median of three specialized runs was 3.62 s. This
comparison used the same inputs and unrecorded JSON output. It includes
startup and input parsing. It is a single comparison on a shared host.
The [benchmark suite](README.md#one-million-requests-per-second) separately
measures repeated runs and a 4,000-connection control.

Both processes exited 1. The complete JSON outputs matched byte for byte.
Both observed 96,445 failed requests, a peak of 165,155 live operations
and 1,630,459,334 operation-ms. A first-pool rejection starts a parent
and one failed call, saving 99 starts. That predicts exactly
`1,010,000,000 − 99 × 96,445 = 1,000,451,945` starts.

From the project directory run the following checks. The release test
checks the full counts. The benchmark compares both executors for 50 ms
and times ten seconds on the specialized path. The opt-in long comparison
runs both paths for the full ten seconds.

```sh
cargo test --release --locked --test execution
cargo build --release --locked
cargo bench --locked --bench performance -- target/release/rlab fanout 3
cargo test --release --locked --test execution full_reference_comparison -- --ignored
```

The [fixture](../../tests/support/star.rs) fixes the call order and seed.
The [planner](../architecture/execution-fidelity.md) excludes any second
pool that could reject after the first call has already started. Do not
apply this speed ratio to queueing, retries, replica sweeps or recording.

## Three ways a faster answer could be wrong

1. **Peak occupancy.** With 1,000 simultaneous requests and one slot in
   the first pool, only 101 operations survive the first tick. During
   launch the scheduler holds all 1,000 parents, the first 100 children
   and one failing attempt. A check at the end of the tick misses the
   peak of 1,101.
2. **Correlation.** In 1,000 requests with two dependencies, each
   dependency is slow on half of them. The 5 ms deadline fails 500 times
   if they are slow together and 1,000 times if they alternate. Marginal
   percentiles and call order are identical. The [paired test](../../tests/execution.rs)
   preserves both cases.
3. **Expired identities.** At one million requests/s with 2 ms work
   and 5 s deadlines, the previous calendar exhausted its pending-action
   budget at 1,998 ms. The same 2,100 ms run now finishes all 2.1 million
   requests with a peak of 2,000 live operations. The scheduler reclaims
   stale generations and retains the original order of valid callbacks.

## Key order

This historical control describes the retired response-cache experiment.
It cannot be run with the current input schema.


At one request per ms for a second, use 100 keys ten times each. The
first service has 100 entries per replica, initially empty, TTL 5 s,
coalescing enabled. Both it and the origin take 1 ms. The fill is
visible to the next tick's arrival. Compare ten consecutive requests
per key with ten passes over all 100 keys.

| Ingress round robin | Origin calls, consecutive | Origin calls, repeated passes |
| --- | ---: | ---: |
| One cache replica | 100 | 100 |
| Ten cache replicas | 1,000 | 100 |

With ten replicas, consecutive requests place a given key once on
each replica. Repeated passes return the key to one replica because
100 is divisible by ten. The same global frequency histogram and the
same initial hit rate imply very different origin demand after scale-out.
