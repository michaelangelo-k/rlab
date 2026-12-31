# Execution measurements

Single release CLI runs on a shared Apple M4, arm64, Darwin 25.6.0.
The [harness](../../benches/performance/main.rs) measures process launch
through exit, including input parsing, inference, simulation, serialization
and recording where requested. Other tests ran on the same host.

| Case | Requests in selected run | Operations in selected run | Starts across 24 runs | Elapsed seconds |
| --- | ---: | ---: | ---: | ---: |
| smoke | 10,000 | 1,010,000 | 24,217,174 | 0.037 |
| recording | 1,000 | 2,000 | 48,014 | 0.039 |
| fanout | 10,000,000 | 1,010,000,000 | 24,239,363,498 | 19.606 |
| volume | 600,000 | 9,600,000 | 230,371,440 | 58.192 |

From the RLab project root run the following.

```sh
cargo build --release --locked
for case in smoke recording fanout volume
do
  cargo bench --locked --bench performance -- target/release/rlab "$case"
done
```

The [star](../../tests/support/star.rs) offers a million requests per second
for 10 ms or 10 s. Each request causes 100 HTTP calls, with the same 1 ms
response on every route. An exact summary counts 101 operations per
request. The [equivalence checks](execution-probes.md) exercise the
conditions for using the shortcut. Its throughput applies to that shape.

The [volume fixture](../../tests/fixtures/volume) sends 10,000 requests/s
for 60 s through HTTP services and PostgreSQL. The [test](../../tests/volume.rs)
checks each route independently. The steady run must serve 600,000 pages
and perform 16 operations per page. The success objective requires every
request to succeed, with a sample floor of 600,000. Five Random runs
provide fewer requests, so the expected CLI status is 3. The test checks
that all requests succeed and only those runs lack enough evidence. Run counts include deduplication of equivalent
response models. Work counters distinguish actual starts from separately
reserved capacity for inspection.

The recording case writes the [timeout example](../../examples/timeout)
with 10 ms buckets and 20 ms checkpoints. See the [storage comparison](matrix.md).
For a different graph, check peak concurrent operations, timer churn,
recording frequency, total probes and the number of compatible fits.
