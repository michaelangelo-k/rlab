# How large a run fits on one machine?

The [dinner rush example](../examples/dinner-rush.md) simulates three
minutes of traffic through 100 services and 20 PostgreSQL databases.
The app receives 1,179,000 requests, with a peak of 16,000 requests/s
lasting 45 seconds. In the first deployment, four maps proxies run out
of workers and 29,733 checkout requests fail. A fifth proxy restores
checkout. That change also starts 679,675 more operations because each
successful quote can now proceed to pricing.

| Maps proxies | Operations | Peak live | Wall seconds | CPU seconds | Peak MiB | Recording MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 74,024,825 | 11,889 | 20.79 | 20.77 | 36.25 | 42.36 |
| 5 | 74,704,500 | 9,210 | 20.54 | 20.53 | 31.41 | 37.48 |

These are single observations of the [two recording commands](../examples/dinner-rush.md#reproduce-the-incident)
with one-second buckets and ten-second checkpoints. Each uses seed 42
and the reference executor. The timer measures elapsed time around
each process and uses `wait4` for CPU time and peak resident bytes.
The runs shared a host with other work.

To size a run, start with the number of external requests and count each
downstream attempt, including retries. Then consider how many operations
can overlap. A slower dependency can consume more memory at the same
request rate because workers, queued calls and timers stay live longer.

## A billion incoming requests with replay

Run the commands on this page from the RLab project root, the directory
containing `Cargo.toml` and `ui/`.

Run `make -C ui billion` with the
[Studio prerequisites](../manual/studio.md#start-locally). The
[broadcast experiment](../manual/studio.md#investigate-a-billion-requests)
uses the reference scheduler with 1 s buckets, 200 ms checkpoints and
grouped events. Each execution has 1,024,000,000 incoming requests,
1,075,200,000 operation starts and 501 checkpoints. The 100 s workload
drains at 100,002 ms exclusive.

Studio can replay the first request in a group from a checkpoint.
It cannot address the other requests in that group.

## Store the Grandstand recordings

Run `make -C ui grandstand GRANDSTAND="$HOME/Grandstand"` with a new
directory. The [ticket and streaming models](../manual/studio.md#follow-a-seat-hold-in-grandstand)
use different recording modes. Ticketing saves individual operations.
Streaming groups failures by route, kind and millisecond.

On an Apple M4 Mac mini with 16 GiB RAM and Rust 1.95.0, the release
build produced these files. Sizes measure file length and exclude the
build directory, filesystem allocation and temporary files.

| Recording | Baseline | Slowdown |
| --- | ---: | ---: |
| Tickets | 34.43 MiB | 35.79 MiB |
| Streaming | 71.15 MiB | 88.03 MiB |

## Index a large service study

The [trace study](../manual/trace-study.md#reproduce-both-runs) projects
67,911 observed calls into 1,112,656,504 synthetic requests per run,
3,755 routes and 782 services. The generated inputs specify
`local_work_ms`, so the engine runs each capacity policy once without
fitting a latency model.

To measure the current **Investigate** view, start the study and wait
for the local address. Time navigation until the graph lists 782 services
and the simulation clock accepts input. Record the viewport and number
of recordings. This measures navigation and rendering after startup and indexing.

## Cost of fitting measured responses

The [calibration example](../../examples/calibration) supplies a response
time for an API and its only dependency. The two scenarios each receive
1,000 requests. RLab tests four possible dispatch times. For each
compatible model it compares the baseline against each selected scenario
with two seeds. The timing includes fitting, verification, all paired
runs and both selected reports.

```sh
cargo build --release --locked
case_dir=examples/calibration
./target/release/rlab run "$case_dir/scene.yaml" "$case_dir/scenarios.yaml" \
  "$case_dir/invariants.yaml" --json
```

The expected exit code is 1. Two of the four dispatch times cause
1,000 timeouts during the slowdown. For this two-service case the median
wall time was **19.03 ms** across three processes (18.74–20.39 ms), median
CPU time was 18.09 ms and peak resident memory was 4.61 MiB.

These figures apply to constant measurements and no contention.
Fitting a deeper graph requires additional baseline passes. Testing
a second latency curve or a different correlation between calls also
adds executions. A large simulation with explicit local costs can run
once. Budget separately for the [calibration passes](../architecture/calibration.md)
when using measured durations.

## Three shorter examples

These measurements use the proposed deployment in each example.
[Black Friday](../examples/black-friday.md) uses 18 search replicas.
[Cascading failure](../examples/cascading-failure.md) allows two attempts.
[Tail latency](../examples/tail-latency.md) uses an 18 ms ranking step.
The harness checks that enabling recording preserves each complete result.

| Example and recording | Requests | Operations | Live peak | Wall ms | Range ms | CPU ms | Peak MiB | File MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `black-friday-off` | 174,000 | 1,452,000 | 1,130 | 188.22 | 183.3–192.5 | 180 | 7.50 | 0.00 |
| `black-friday-replay` | 174,000 | 1,452,000 | 1,130 | 269.34 | 266.6–271.0 | 260 | 13.72 | 1.59 |
| `cascading-failure-off` | 135,000 | 1,061,872 | 4,347 | 141.64 | 141.2–142.3 | 130 | 10.45 | 0.00 |
| `cascading-failure-replay` | 135,000 | 1,061,872 | 4,347 | 261.14 | 260.9–262.2 | 250 | 18.91 | 3.03 |
| `tail-latency-off` | 60,000 | 2,580,000 | 3,002 | 345.06 | 344.5–352.1 | 340 | 10.22 | 0.00 |
| `tail-latency-replay` | 60,000 | 2,580,000 | 3,002 | 514.00 | 508.9–515.9 | 500 | 18.22 | 4.29 |

## One million requests per second

The [fanout benchmark](execution-probes.md) sends one million requests/s
to a service that calls 100 distinct HTTP services for each request.
The first connection pool has either 4,000 or 1,600 slots. A refusal
there prevents the remaining 99 calls for that request. In the
constrained case the ten-second run loses 96,445 requests.

| Case | Operations | Failed requests | Wall ms | Range ms | CPU ms | Peak MiB |
|---|---:|---:|---:|---:|---:|---:|
| `star-4000-50ms-reference` | 5,050,000 | 0 | 2,006.48 | 2,002.9–2,021.7 | 1,990 | 185.62 |
| `star-4000-50ms-fanout` | 5,050,000 | 0 | 27.45 | 26.7–28.0 | 20 | 6.56 |
| `star-4000-10000ms-fanout` | 1,010,000,000 | 0 | 4,024.47 | 4,003.0–4,092.4 | 4,010 | 6.56 |
| `star-1600-50ms-reference` | 5,005,549 | 449 | 1,999.45 | 1,982.7–2,006.1 | 1,980 | 185.41 |
| `star-1600-50ms-fanout` | 5,005,549 | 449 | 26.67 | 26.6–28.2 | 20 | 6.52 |
| `star-1600-10000ms-fanout` | 1,000,451,945 | 96,445 | 4,050.03 | 3,969.0–5,149.6 | 4,040 | 6.56 |

For each 50 ms workload the harness compares the entire JSON response
from both executors byte for byte. The benchmark times the specialized executor for ten seconds of traffic.
The [separate long comparison](execution-probes.md#full-report-comparison)
checks the constrained ten-second report against the reference executor. The harness checks the operation count against
the number of rejected requests. The [fixture](../../tests/support/star.rs)
has no retries, queues, network delay, database calls or recordings.
The dinner rush example includes queues, network delay and database
calls. It needs the general scheduler. Use its measurements when sizing
a comparable run.

See [the full measurements](matrix.md) for all axes, checkpoint reads,
query latency, storage, deployment sweeps and CPU profiles.

## Reproduce the measurements

Run these commands from the RLab project root on macOS with `/usr/bin/time`, or Linux
with GNU time installed there. The benchmark launches a separate release
process for every case, waits for it to finish, checks its result and
emits one JSON object per line. Only the benchmark writes temporary
inputs. It removes its directory on exit. Use a short smoke test first.

```sh
cargo build --release --locked
cargo bench --locked --bench performance -- target/release/rlab smoke
bench_dir=$(mktemp -d)
for suite in core long recordings sweeps examples fanout
do
  cargo bench --locked --bench performance -- target/release/rlab "$suite" 3 \
    > "$bench_dir/$suite.ndjson" || break
done
```

To compare builds, pass a different compatible release binary as the
first argument. The [workloads](../../benches/performance/cases.rs)
use the current scene and scenario syntax. The `fanout` and `recordings` suites
also require the `--executor` switch.

For example, summarize the repeated measurements with `jq`.

```sh
jq -s 'group_by(.case)[] |
  {case: .[0].case, median_wall_ms: (map(.wall_s) | sort | .[1] * 1000),
   peak_MiB: (map(.peak_bytes) | max / 1048576)}' "$bench_dir/core.ndjson"
```

### Measurement boundary

The CLI benchmarks for dinner rush, calibration, the three shorter
examples and fanout ran on 26 December 2026 on a
Mac mini with an Apple M4, ten logical cores, 16 GiB RAM and macOS
26.6.2. The release build used Rust 1.95.0 for `aarch64-apple-darwin`.
The host was shared and the runs used no CPU pinning or cache eviction.

Dinner rush, the three shorter examples and the two fanout workloads
used the release binary with SHA-256 prefix `67ffe6160ec0`. These
inputs specify explicit local work. The separate calibration measurement
used binary `58320da48a09` with the same compiler and platform.
The [full matrix](matrix.md) records the preceding measurements from
25 December on build `e3c57de30049`, before calibration.

Except for dinner rush, each of these CLI wall times is the median of
three fresh process invocations. The range spans the fastest and slowest.
Timings include process startup, reading and compiling the inputs,
the requested work, closing the recording if any and writing JSON
stdout. Dinner rush and calibration use `wait4` for resource counters.
The other rows include launching `/usr/bin/time`. The benchmark's fixture
generation and result assertions happen outside that interval. Peak MiB
is the largest resident set reported for a child across the three trials.
CPU ms is the median of child user plus system time. A dash means both
CPU counters rounded to zero at the timer's 10 ms resolution. A file size
of zero means recording was disabled.

The [harness](../../benches/performance/main.rs) checks expected counts
for generated runs, compares recorded results with their controls,
compares full frames after seeks, checks chart lengths and verifies the
number of executed deployments. The harness uses synthetic fixtures.
These timings measure the cost of running RLab locally. Actual deployed
systems have different capacity limits and latency distributions.

## Thirty minutes of traffic across 360 user journeys

The [delayed cleanup run](../examples/cleanup-schedules.md#reproduce-the-delayed-run)
processed 15,438,563 requests including cleanup, starting 133,730,141
operations. Recording ten-second metric buckets took about 80 seconds
on a 16 GiB Apple M4 Mac mini while three other simulations ran alongside
it. This is a single wall time measurement of the release binary with
the reference executor. By the last tick the
scan count reaches 1,800,999 × 4,452 = 8,018,047,548 weighted units. The previous
budget of one billion stopped the run early. The [current budget](../architecture/execution.md#resource-limits)
allows it to finish. Larger runs may use more CPU time and disk space.
