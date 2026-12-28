# When should the cleanup job run?

Moving the start of a cleanup job from minute zero to minute nine caused
64,814 requests to fail across 300 user journeys. Every cleanup operation
succeeded in both runs.

The model includes 393 services and a PostgreSQL database for permissions.
Its 360 user journeys generate 14,898,563 requests
over 30 minutes. Each schedule also issues 540,000 cleanup operations.
The model allows one extra second after the last scheduled arrivals.
The traffic and service graph are synthetic.

## Compare the schedules

The [scene](../../examples/cleanup-schedules/scene.json) and
[checks](../../examples/cleanup-schedules/invariants.json) stay fixed.
Each row links to the scenario, the exact JSON report returned to an agent
and a CSV of ten-second intervals.
The [journey map](../../examples/cleanup-schedules/outputs/journeys.json)
lists the service paths used for the illustration.

| Scenario | Start | Cleanup operations per second | Failed user requests | Journeys with failures | Outputs |
| --- | ---: | --- | ---: | ---: | --- |
| [Baseline](../../examples/cleanup-schedules/scenarios.json) | 00:00 | 900 for 10 min | 0 | 0 | [Report](../../examples/cleanup-schedules/outputs/baseline.json) · [CSV](../../examples/cleanup-schedules/outputs/baseline.csv) |
| [Delayed](../../examples/cleanup-schedules/delayed.json) | 09:00 | 900 for 10 min | 64,814 | 300 | [Report](../../examples/cleanup-schedules/outputs/delayed.json) · [CSV](../../examples/cleanup-schedules/outputs/delayed.csv) |
| [One-third rate](../../examples/cleanup-schedules/third.json) | 09:00 | 300 for 30 min | 0 | 0 | [Report](../../examples/cleanup-schedules/outputs/third.json) · [CSV](../../examples/cleanup-schedules/outputs/third.csv) |
| [Half rate](../../examples/cleanup-schedules/half.json) | 09:00 | 450 for 20 min | 63 | 3 | [Report](../../examples/cleanup-schedules/outputs/half.json) · [CSV](../../examples/cleanup-schedules/outputs/half.csv) |
| [Fast first](../../examples/cleanup-schedules/fast-first.json) | 09:00 | 900 for 5 min, then 300 for 15 min | 0 | 0 | [Report](../../examples/cleanup-schedules/outputs/fast-first.json) · [CSV](../../examples/cleanup-schedules/outputs/fast-first.csv) |
| [Fast first, earlier surges](../../examples/cleanup-schedules/fast-first-early.json) | 09:00 | 900 for 5 min, then 300 for 15 min | 20,284 | 256 | [Report](../../examples/cleanup-schedules/outputs/fast-first-early.json) · [CSV](../../examples/cleanup-schedules/outputs/fast-first-early.csv) |
| [Slow first](../../examples/cleanup-schedules/slow-first.json) | 09:00 | 300 for 15 min, then 900 for 5 min | 0 | 0 | [Report](../../examples/cleanup-schedules/outputs/slow-first.json) · [CSV](../../examples/cleanup-schedules/outputs/slow-first.csv) |
| [Slow first, earlier surges](../../examples/cleanup-schedules/slow-first-early.json) | 09:00 | 300 for 15 min, then 900 for 5 min | 0 | 0 | [Report](../../examples/cleanup-schedules/outputs/slow-first-early.json) · [CSV](../../examples/cleanup-schedules/outputs/slow-first-early.csv) |

Reducing the delayed job from 900 to 300 operations per second brought
the peak from 240 to 229 open connections. The slower job runs from
minute 9 to minute 39. The same user traffic ends at minute 30, leaving
nine minutes without new user requests.

The earlier surges move 1,624 of the 2,736 user traffic streams four
minutes earlier. Request counts and cleanup schedules stay fixed within
each pair. Changing the order of the two phases kept the job within
20 minutes and avoided user failures under both traffic patterns.

**Why does every run exit with status 1?** The client pools allow up to
2,280 sessions against a database limit of 240. The built-in capacity
check flags that risk in every run, even when no requests fail. The
first connection refusal in the delayed run occurs about 7 minutes
35 seconds after cleanup starts.

## Read the time series

Each CSV row covers virtual time from `start_ms` inclusive to `end_ms`
exclusive. The final row spans one second. User requests and cleanup
starts count arrivals. Failed user replies count outcomes in the interval
when the response fails. In the delayed run, 71,490 refused database
connections resulted in 64,814 failed user requests. A request can issue
multiple database calls.

The two maxima measure open connections in the cleanup pool and across
the database. Each is the highest settled count at the end of a simulated
tick in the interval. The peaks may occur at different times.
`at_capacity_ms` measures time at the database connection limit.

## Reproduce the delayed run

With `jq` installed, run the following from the RLab project root.
The binary recording stays in a temporary directory. The report includes cleanup in
`requests`. Subtract `routes["cleanup.run"].attempts` for the user total.

```sh
cargo build --release --locked
dir=examples/cleanup-schedules
out=$(mktemp -d)
run_status=0
target/release/rlab run "$dir/scene.json" "$dir/delayed.json" "$dir/invariants.json" \
  --executor reference --json --record "$out/delayed.rlab" --mode metrics \
  --bucket 10000ms > "$out/delayed.json" || run_status=$?
test "$run_status" -eq 1 &&
  cmp "$out/delayed.json" "$dir/outputs/delayed.json" &&
  sh "$dir/series.sh" "$out/delayed.rlab" > "$out/delayed.csv" &&
  cmp "$out/delayed.csv" "$dir/outputs/delayed.csv"
```

The [extraction script](../../examples/cleanup-schedules/series.sh)
checks the series against the report. To reproduce another schedule, use
the input and both outputs from its row with a fresh temporary directory.
All inputs specify seed 91.
