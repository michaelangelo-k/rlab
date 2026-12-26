# Performance measurements

Read the [hardware, measurement boundary and reproduction commands](README.md#measurement-boundary)
before comparing builds. Each row represents three invocations. Compare
cases within a group first. Several variables change between groups.

## Core simulation

`Operations` counts external requests and all downstream attempts.
`Live peak` is the maximum number of simultaneous operations, including
work that starts and finishes within the same tick. Throughput divides
the operation count by median wall time in seconds and expresses it
in millions per second.
`Sim s/s` divides the workload horizon by the same wall time. Both rates
include the time to drain after injection ends.

| Case | External requests | Operations | Wall ms | Range ms | CPU ms | Peak MiB | Live peak | M ops/s | Sim s/s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `groups-10` | 300,000 | 3,000,000 | 354.05 | 353.8–356.7 | 340 | 7.28 | 600 | 8.47 | 28.2 |
| `groups-30` | 300,000 | 3,000,000 | 384.27 | 383.9–386.4 | 370 | 10.98 | 600 | 7.81 | 26.0 |
| `services-5` | 250,000 | 250,000 | 16.86 | 16.6–17.0 | 10 | 3.44 | 100 | 14.83 | 296.6 |
| `services-10` | 250,000 | 250,000 | 16.71 | 16.6–17.1 | 10 | 3.58 | 100 | 14.96 | 299.2 |
| `services-50` | 250,000 | 250,000 | 18.51 | 18.2–18.6 | 10 | 4.14 | 100 | 13.50 | 270.1 |
| `services-100` | 250,000 | 250,000 | 20.17 | 20.0–20.3 | 10 | 4.77 | 100 | 12.39 | 247.9 |
| `services-500` | 250,000 | 250,000 | 30.71 | 30.6–31.7 | 20 | 8.66 | 500 | 8.14 | 162.8 |
| `services-1000` | 250,000 | 250,000 | 42.57 | 41.3–43.9 | 30 | 14.95 | 1,000 | 5.87 | 117.5 |
| `replicas-10` | 250,000 | 250,000 | 16.61 | 16.6–17.6 | 10 | 3.28 | 100 | 15.05 | 301.0 |
| `replicas-100` | 250,000 | 250,000 | 17.54 | 17.5–18.1 | 10 | 3.30 | 100 | 14.25 | 285.1 |
| `replicas-1000` | 250,000 | 250,000 | 18.89 | 18.6–19.1 | 10 | 3.45 | 100 | 13.24 | 264.7 |
| `replicas-10000` | 250,000 | 250,000 | 18.90 | 18.8–19.4 | 10 | 4.58 | 100 | 13.23 | 264.5 |
| `rps-100` | 200 | 400 | 3.78 | 3.7–3.8 | — | 3.31 | 2 | 0.11 | 528.6 |
| `rps-1000` | 2,000 | 4,000 | 3.42 | 3.4–3.5 | — | 3.31 | 4 | 1.17 | 584.2 |
| `rps-10000` | 20,000 | 40,000 | 3.51 | 3.3–3.5 | — | 3.28 | 40 | 11.40 | 569.9 |
| `rps-100000` | 200,000 | 400,000 | 4.23 | 3.6–4.4 | — | 3.28 | 400 | 94.60 | 473.0 |
| `rps-1000000` | 2,000,000 | 4,000,000 | 9.87 | 9.8–10.7 | — | 3.30 | 4,000 | 405.41 | 202.7 |
| `fanout-1` | 20,000 | 40,000 | 3.60 | 3.5–6.1 | — | 3.28 | 40 | 11.12 | 556.2 |
| `fanout-4` | 20,000 | 100,000 | 13.96 | 13.7–15.7 | 10 | 3.72 | 100 | 7.16 | 143.3 |
| `fanout-10` | 20,000 | 220,000 | 27.66 | 27.2–28.5 | 20 | 3.97 | 220 | 7.95 | 72.3 |
| `fanout-50` | 20,000 | 1,020,000 | 133.31 | 131.2–138.0 | 120 | 5.58 | 1,020 | 7.65 | 15.0 |
| `fanout-100` | 20,000 | 2,020,000 | 272.71 | 268.7–275.6 | 260 | 7.41 | 2,020 | 7.41 | 7.3 |
| `depth-1` | 20,000 | 20,000 | 4.90 | 4.8–5.0 | — | 3.23 | 20 | 4.08 | 408.5 |
| `depth-5` | 20,000 | 100,000 | 14.93 | 14.8–15.3 | 10 | 3.83 | 100 | 6.70 | 134.0 |
| `depth-10` | 20,000 | 200,000 | 27.96 | 27.7–28.3 | 20 | 4.30 | 200 | 7.15 | 71.5 |
| `depth-20` | 20,000 | 400,000 | 54.13 | 53.8–54.2 | 50 | 4.89 | 400 | 7.39 | 36.9 |
| `depth-50` | 20,000 | 1,000,000 | 137.32 | 134.4–137.5 | 130 | 6.39 | 1,000 | 7.28 | 14.6 |
| `seconds-1` | 1,000 | 2,000 | 3.81 | 3.8–3.9 | — | 3.28 | 4 | 0.52 | 262.2 |
| `seconds-10` | 10,000 | 20,000 | 3.92 | 3.4–4.0 | — | 3.30 | 4 | 5.10 | 2,552.4 |
| `seconds-100` | 100,000 | 200,000 | 4.44 | 4.0–4.7 | — | 3.30 | 4 | 45.02 | 22,510.1 |
| `seconds-1000` | 1,000,000 | 2,000,000 | 12.03 | 11.6–12.1 | — | 3.30 | 4 | 166.30 | 83,150.3 |
| `pool-8` | 100,000 | 200,000 | 3.85 | 3.8–4.2 | — | 3.34 | 37 | 51.91 | 1,297.9 |
| `pool-128` | 100,000 | 200,000 | 3.67 | 3.6–3.7 | — | 3.31 | 80 | 54.55 | 1,363.6 |
| `pool-4096` | 100,000 | 200,000 | 3.87 | 3.7–3.9 | — | 3.30 | 80 | 51.70 | 1,292.6 |
| `healthy` | 100,000 | 200,000 | 23.46 | 23.4–23.7 | 20 | 3.64 | 80 | 8.52 | 213.1 |
| `partial` | 100,000 | 200,000 | 23.87 | 23.8–23.9 | 20 | 3.61 | 80 | 8.38 | 209.4 |
| `outage` | 100,000 | 200,000 | 23.44 | 23.3–24.1 | 20 | 3.62 | 80 | 8.53 | 213.3 |
| `retry` | 100,000 | 279,900 | 30.80 | 30.4–30.8 | 20 | 3.97 | 400 | 9.09 | 162.3 |
| `saturated` | 100,000 | 200,000 | 24.83 | 24.3–25.3 | 20 | 3.66 | 80 | 8.05 | 201.3 |
| `volume-60` | 600,000 | 9,600,000 | 1,152.82 | 1,143.8–1,204.7 | 1,140 | 4.30 | 320 | 8.33 | 52.0 |
| `volume-600` | 6,000,000 | 96,000,000 | 14,189.77 | 13,925.5–17,927.9 | 12,930 | 4.34 | 320 | 6.77 | 42.3 |

### What the harness varies

The [case generator](../../benches/performance/cases.rs) fixes seed 42.
Unless specified below, service routes take two milliseconds of local
work, each replica has 4,096 workers and outbound HTTP/1.1 connections
use 100 ms timeouts and 4,096 permits. No queueing, retries or network
delay are configured in these healthy cases. All run without recording.
The default executor uses the specialized path for the two-service
`rps`, `seconds`, `pool` and `fanout-1` cases. Each of these has one
direct downstream call. The other cases require the reference path.
Even `fanout-4` sends all four calls to the same pool. The separate
[101-service benchmark](README.md#one-million-requests-per-second)
calls 100 distinct services.

| Prefix | Independent variable | Held constant |
| --- | --- | --- |
| `groups` | 10 or 30 groups of ten services | Each group has one entry service calling its nine distinct dependencies. All services have six replicas. Split 30,000 RPS evenly across groups for ten seconds. |
| `services` | Independent services, each with a separate stream | 50,000 total RPS for five seconds, one replica per service and no downstream calls. |
| `replicas` | Instances of one service | One stream at 50,000 RPS for five seconds with no downstream calls. |
| `rps` | Requests/s at one entry point | Two seconds, one downstream call per request. |
| `fanout` | Calls to the same downstream route per request | Two seconds at 10,000 RPS. The entry point waits for all replies. |
| `depth` | Levels in the chain, including the entry point | Two seconds at 10,000 RPS, one call at each non-leaf level. Local work overlaps because the calls start at admission. |
| `seconds` | Workload duration | 1,000 RPS at the entry point and one downstream call per request. |
| `pool` | Outbound permits | 20,000 RPS for five seconds with one downstream call per request. Each permit can serve 500 calls/s. Eight permits reject 80,000 of 100,000 calls. |
| `volume` | Duration of the [five-service, two-database fixture](../../tests/fixtures/volume) | 10,000 RPS. Each request creates 16 operations. Each client replica has 128 connections per database. The shared and private database limits match the combined pool sizes of 6,656 and 1,024. |

### Why failure counts differ

Each failure case offers 100,000 external requests at 20,000 RPS over
five seconds to an API calling two replicas of a data service. The event
lasts from 1,000 ms inclusive to 3,000 ms exclusive. The benchmark checks
each count against the expected result. The CLI can exit zero despite
failed requests if no configured check trips.

| Case | Failed external requests | Reason |
| --- | ---: | --- |
| `healthy` | 0 | Both replicas are available throughout. |
| `partial` | 20 | Each of the 20 reusable sessions pinned to the unavailable replica fails once. Newly opened sessions use the other replica. |
| `outage` | 40,000 | Every call in the two-second outage loses its only attempt. |
| `retry` | 39,800 | Two retries spaced five milliseconds apart let requests from the final ten milliseconds recover. The outage adds 40,000 second attempts and 39,900 third attempts. |
| `saturated` | 24,000 | With eight workers on each of two replicas and two milliseconds per call, only 16,000 of the 40,000 affected calls fit. |

## Storage and checkpoint cost

The first six rows run 10,000 RPS for ten seconds with one downstream
call per request. The last three run 1,000 RPS for 1,000 seconds.
Recording uses one-second metric buckets and the reference executor.
The suffix on replay and detailed modes specifies the checkpoint period.
The last column compares each case with its matching unrecorded reference
run. The two rows `off` and `off-long` use the default executor, which
can specialize this workload when no recording is requested.

| Mode | Wall ms | Range ms | CPU ms | Peak MiB | File KiB | Wall / reference |
|---|---:|---:|---:|---:|---:|---:|
| `off` | 4.28 | 4.2–5.9 | — | 3.31 | 0 | 0.18× |
| `off-reference` | 24.25 | 23.6–24.3 | 20 | 3.50 | 0 | 1.00× |
| `metrics` | 28.19 | 27.6–29.1 | 20 | 5.00 | 16 | 1.16× |
| `replay1s` | 29.58 | 29.4–29.7 | 20 | 5.25 | 104 | 1.22× |
| `replay100ms` | 43.34 | 43.1–43.6 | 30 | 6.50 | 876 | 1.79× |
| `detailed1s` | 103.74 | 103.2–103.8 | 90 | 8.88 | 2,696 | 4.28× |
| `off-long` | 12.66 | 12.5–12.7 | — | 3.30 | 0 | 0.05× |
| `off-reference-long` | 274.00 | 273.0–277.9 | 260 | 3.38 | 0 | 1.00× |
| `metrics-long` | 347.44 | 344.7–348.0 | 330 | 6.00 | 720 | 1.27× |

For this short workload the one-second period writes 11 checkpoints,
including tick zero and the start of drain. A 100 ms period writes
101 checkpoints. The difference in median total run time is about
14 ms for the 90 additional checkpoints. This compares two complete
runs. Serialization cost also depends on the number of pending timers,
live requests and retained sessions at each cut.

## Seeking and reading charts

Each seek reopens the file in a fresh CLI process. The harness compares
the entire JSON report at each tick against direct replay from zero.
The three samples span the start, interior and end of a checkpoint
interval. The measured restore path includes reading the recording,
reconstructing the model, decoding a checkpoint and executing through
the requested tick.

| Query | Wall ms | Range ms | CPU ms | Peak MiB | Response KiB |
|---|---:|---:|---:|---:|---:|
| `direct-2673ms` | 9.20 | 9.2–9.3 | — | 3.61 | 10.7 |
| `inspect-2673ms` | 5.97 | 5.7–6.0 | — | 5.16 | 10.7 |
| `direct-5000ms` | 13.87 | 13.8–14.4 | 10 | 3.62 | 10.8 |
| `inspect-5000ms` | 4.36 | 4.2–4.4 | — | 5.17 | 10.8 |
| `direct-9999ms` | 24.14 | 23.7–24.2 | 20 | 3.61 | 10.8 |
| `inspect-9999ms` | 6.69 | 6.5–6.9 | — | 5.16 | 10.8 |
| `series-1s` | 4.01 | 3.8–4.2 | — | 4.86 | 3.8 |
| `series-5s` | 3.93 | 3.6–4.4 | — | 4.81 | 1.1 |
| `series-10ms` | 30.63 | 30.1–30.7 | 20 | 10.52 | 333.1 |
| `series-long` | 24.51 | 24.4–24.7 | 20 | 11.34 | 337.0 |

`series-1s` and `series-5s` read `pool.open_connections` from the ten-second
recording, returning 11 and three points respectively. With `series-10ms`
the simulator must reconstruct observations at finer resolution, returning
1,001 points. The last bucket includes two ticks of drain. `series-long`
also returns 1,001 points. Its 1,000 seconds of workload plus drain are
already stored at the requested one-second resolution.

## Deployment sweeps

One command explores all replica counts from 1 through the stated
maximum. Each configuration runs one service for ten milliseconds at
10,000 RPS. This deliberately short experiment emphasizes setup and
report construction. For a larger model, budget for the cost of each
simulation as well.

| Configurations | Wall ms | Range ms | CPU ms | Peak MiB | Response KiB | Configurations/s |
|---:|---:|---:|---:|---:|---:|---:|
| 1 | 3.86 | 3.6–3.9 | — | 3.45 | 1.0 | 259 |
| 10 | 4.06 | 3.8–4.2 | — | 3.83 | 5.9 | 2,461 |
| 100 | 8.77 | 7.9–9.0 | — | 4.56 | 55.1 | 11,399 |
| 1,000 | 54.57 | 54.1–55.1 | 50 | 9.81 | 548.2 | 18,325 |

## CPU samples

On macOS, collect a separate two-second sample of a release binary as
follows. Sampling perturbs the run, so these captures are outside the
timed trials. Run in `rlab/` and replace the binary path when examining
another build.

```sh
work=$(mktemp -d)
sed 's/duration: 60s/duration: 300s/' tests/fixtures/volume/scenarios.yaml > "$work/load.yaml"
target/release/rlab run tests/fixtures/volume/scene.yaml "$work/load.yaml" \
  tests/fixtures/volume/invariants.yaml --json > "$work/report.json" &
pid=$!
/usr/bin/sample "$pid" 2 1 -file "$work/volume.sample"
wait "$pid"
```

These historical profiles compare two development builds from before
the executor split. The 300-second workload produced 1,529 samples on
the later build.
The most frequent leaf frames were scheduling a future action
(`World::later`, 199), copying memory (`_platform_memmove`, 170),
settling immediate actions (`World::settle`, 143) and starting an operation
(`World::start`, 111). In 1,535 baseline samples the corresponding counts
were 180, 195, 135 and 72. Leaf counts describe where the sampling timer
interrupted the process. A memory copy can serve several callers.

Two other captures helped identify specific changes.

* At 1,000 requests/s over 75 seconds with 10,000 replicas and two
  milliseconds of local work per request, 1,357 of 1,365 baseline samples
  ended in `world::run`. The hottest instruction offsets were in the
  inlined worker-pressure scan. The scheduler revisits replicas
  with active workers and observes the first idle tick to reset the
  sustained counters. See `replicas-10000` above for the separate timed
  case at higher load.
* In an intermediate recording build, writing JSON directly to the
  compression stream produced 1,131 of 1,520 samples in `__bzero`.
  Buffering the writes in 64 KiB chunks reduced the median for `detailed1s`
  from 3,894 ms to 104 ms in the next build. The short unrecorded control
  was approximately 25 ms in both builds. The earlier recording build
  had binary SHA-256 prefix `21e884559808af00`. Its timings describe a
  development iteration separate from the pre-change baseline.
