# Size a service for the busiest second

Can a service still reject requests if it has enough workers for its busiest
second? In this experiment, `MS_24560` drops eight. The recorded millisecond
events show why.

The observations come from [Alibaba's 2022 production trace](https://github.com/alibaba/clusterdata/tree/master/cluster-trace-microservices-v2022).
The two RLab recordings test **synthetic demand and capacity**. Their failures
describe these models only. Alibaba publishes the data for
[research and study](https://github.com/alibaba/clusterdata#our-motivation).
Keep the archive, filtered calls and recordings local.

## Reproduce both runs

Use the [Studio prerequisites](studio.md#start-locally) and Python 3.10 or
later. Run these commands in one shell from the RLab project root, where
`Cargo.toml` and `ui/` live.
The importer streams the 223 MB archive. Allow about 800 MB for the two
recordings.

```sh
make -C ui engine ui.wasm
work=$(mktemp -d)
url=https://aliopentrace.oss-cn-beijing.aliyuncs.com/v2022MicroservicesTraces/CallGraph
curl -fL "$url/CallGraph_0.tar.gz" -o "$work/CallGraph_0.tar.gz"
python3 ui/trace_import.py "$work/CallGraph_0.tar.gz" "$work/calls.csv"
python3 ui/study.py "$work/calls.csv" "$work/P95" --percentile 95
python3 ui/study.py "$work/calls.csv" "$work/Peak" --percentile 100
```

The study verifies the filtered CSV against the digest for this exact
selection. If you already have the matching CSV, you can skip the download
and import steps.

Both runs return [status 1](cli.md#automate-the-decision) because checks
fail. The commands keep the reports separate and stop on status 2
(invalid input or interrupted execution) or 3 (incomplete result).

```sh
engine=./target/release/rlab
record_trace_study() {
  dir="$work/$1"
  "$engine" run "$dir/scene.json" "$dir/scenarios.json" "$dir/invariants.json" \
    --record "$work/Alibaba · $1.rlab" --mode replay --bucket 1s --checkpoint 1s \
    --json > "$dir/results.json" || test "$?" -eq 1
}
record_trace_study P95 && record_trace_study Peak &&
uv run --no-project --python '>=3.10' --with pyyaml==6.0.5 python ui/bridge.py \
  --study "$work/calls.csv" --port 49176 "$work/Alibaba · Peak.rlab" "$work/Alibaba · P95.rlab"
```

Open [Studio on this machine](http://127.0.0.1:49176/). Studio opens P95 in
**Investigate**. In **Simulation**, [play or scrub the recording](studio.md#play-a-recording-in-investigate)
to see which configured connections carried traffic and where operations
failed. Switch to **Observed** to [follow the sampled calls](studio.md#trace-a-path-through-the-service-graph).
The views share a service selection and keep separate clocks. The model
changes the timing of demand. Use the recording menu to compare P95 with
Peak. Both use the same workload, seed and rules.

| Result over 180 seconds | P95 | Peak |
| --- | ---: | ---: |
| Offered requests | 1,112,656,504 | 1,112,656,504 |
| Workers across 782 services | 160,331 | 239,957 |
| Configured slots across 1,297 pools | 117,152 | 127,456 |
| Failed requests | 60,680,681 | 356,411 |
| Paths below 99.9% in at least one 10 s window | 1,702 | 255 |
| Failed requests at `MS_24560` | 4,232,742 | 8 |

Peak reaches 99.968% aggregate success, yet 14 paths lose more requests
than before. Worker and pool sizes change together. Use the request total
for overall impact. A failed downstream attempt can also fail its caller.

## Explain the eight losses

Choose Peak and **Simulation**. Press **/**, find `MS_24560` and scrub to
119–120 s. The model offers this service 79,970,190 requests over the run.
Each admitted request occupies one worker for 1 ms. At 119 s, seven
streams offer 3,791,521 requests/s. Peak assigns 3,793
workers. Each stream carries its fractional arrivals to the next tick.
Eight ticks receive 3,794 arrivals each. With no waiting room, one request
fails at each tick. The first is at 119,053 ms and the last at 119,999 ms.
In the service details, choose **First queue full** under the operation.
The state inspector shows the worker count at the end of that millisecond.
Choose **Follow on map** to [follow the failed request](studio.md#follow-a-request-on-the-map).
Replay groups matching failures within a tick. Studio can follow the
first request in each group. Here each group has just one request.
The first loss, request `#966654097`, starts and ends at the cache
at 119,053 ms because the model sends demand there directly.
Close the request and use **Source** under the operation to find
sampled traces containing its original interface. Those traces describe
the observed traffic and have their own request IDs and timestamps.

To test a single variable, choose **Build** in Peak with `MS_24560`
selected. Change **Workers per replica** from 3,793 to 3,794 and choose
**Run…**, then **Run simulation**. In **Compare**, keep Peak as the
baseline. The local rerun changed only the worker count. Of 3,755 route
reports, only `MS_24560.mc_from_MS_51052_1834` changed. Its failures
fell from eight to zero. Total failures fell from 356,411 to 356,403.
All 414 failed checks remained. This service met its availability target
in both runs even though the eight requests were lost in the first.

To inspect the eight events in the same shell, stop Studio with
`Ctrl+C` and query the saved Peak recording.

```sh
"$engine" events "$work/Alibaba · Peak.rlab" --kind queue_full \
  --target MS_24560.mc_from_MS_51052_1834 --limit 8 --json
```

## Read the source and the model separately

**Observed calls.** In shard 0, service `S_78126003` has 158,235 records.
The [importer](../../ui/trace_import.py) excludes 85,698 unresolved
or self observations and 190 observations with 95 conflicting call IDs.
It groups the rest by trace and RPC ID, retaining the earliest start and
longest response. This leaves 67,911 calls across 1,456 traces. Each call
appears at both endpoints. A service's response times cover incoming and
outgoing calls. A time selection includes starts in `[start, end)`.

Try `MS_72494` and trace `T_21915432593`. Of 502 calls, 500 have a matching
parent ID and service. Across the shard selection only 8,723 calls have such
a link. Missing spans and imperfect timing limit causal interpretation.

**Offered traffic.** The [projection](../../ui/study.py) groups by caller,
destination, call type and interface. It scales counts by 16,384 and spreads
each group uniformly from its first through its last occupied second.
Starting with 180 s windows, it gives the busiest paths the finest 5, 10,
30 or 60 s windows that fit the stream and scan limits. It rounds rates to
whole requests/s and splits streams above one million/s. Rounding adds 2,680
requests. Of all offers, 47.3% fall in seconds with no observation on that
path. Production throughput cannot be inferred from these rates.

**Execution.** Each of 3,123 paths is independent. Cache calls from actors
that also receive traffic become 1,142 direct paths at the cache. The other
1,981 use one HTTP/1.1 hop, a shared pool per caller and destination, and
a 50 ms timeout. Source protocol labels preserve origin only. The model
omits protocol-specific behavior, trace fanout and retries. The projection
sets each destination's `local_work_ms` to its median incoming response
time clamped to 1–20 ms. This assumes the destination spends that time
on local work. The study does not fit end-to-end `latency_ms` measurements.
Dispatch takes 1 ms in parallel. Each service has one replica and no queue.

**Sizing.** For each worker group and pool, sum the active streams' rates
times their holding times in seconds. Use the nearest-rank 95th percentile
or maximum over active seconds, round up and add one slot. This sizes for
one-second averages. The scheduler still admits requests every millisecond.
