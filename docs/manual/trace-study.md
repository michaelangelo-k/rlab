# Explore sampled calls beside a synthetic model

The optional adapter uses [Alibaba's 2022 production trace](https://github.com/alibaba/clusterdata/tree/master/cluster-trace-microservices-v2022).
It separates observed calls from simulated demand and capacity. The
resulting stress experiment examines how two capacity policies handle
uneven demand. Alibaba publishes the data for
[research and study](https://github.com/alibaba/clusterdata#our-motivation).
Keep the archive, filtered calls and recordings local.

## Reproduce both runs

Use the [Studio prerequisites](studio.md#start-locally) and Python 3.10 or
later. Run these commands in one shell from the RLab project root, where
`Cargo.toml` and `ui/` live.
The importer streams the archive.

```sh
make -C ui engine ui.wasm
work=$(mktemp -d)
url=https://aliopentrace.oss-cn-beijing.aliyuncs.com/v2022MicroservicesTraces/CallGraph
curl -fL "$url/CallGraph_0.tar.gz" -o "$work/CallGraph_0.tar.gz"
python3 ui/adapters/trace_import.py "$work/CallGraph_0.tar.gz" "$work/calls.csv"
python3 ui/adapters/study.py "$work/calls.csv" "$work/P95" --percentile 95
python3 ui/adapters/study.py "$work/calls.csv" "$work/Peak" --percentile 100
```

The study verifies the filtered CSV against the digest for this exact
selection. If you already have the matching CSV, you can skip the download
and import steps.

Check [CLI status](cli.md) and each report. A violation can produce a
recording. Inspect incomplete results before interpreting a comparison.

```sh
engine=./target/release/rlab
record_trace_study() {
  dir="$work/$1"
  "$engine" run "$dir/scene.json" "$dir/scenarios.json" "$dir/invariants.json" \
    --record "$work/Alibaba · $1.rlab" --bucket 1s --checkpoint 1s \
    --json > "$dir/results.json" || test "$?" -eq 1
}
record_trace_study P95 && record_trace_study Peak &&
uv run --no-project --python '>=3.10' --with pyyaml==6.0.5 python ui/bridge.py \
  --study "$work/calls.csv" --port 49176 "$work/Alibaba · Peak.rlab" "$work/Alibaba · P95.rlab"
```

Open [Studio on this machine](http://127.0.0.1:49176/). Studio opens P95 in
**Investigate**. In **Simulation**, [play the recording](studio.md#play-a-recording-in-investigate).
In **Observed**, [trace sampled calls](studio.md#trace-a-path-through-the-service-graph).
The adapter verifies the source selection and supplies the observation
window and slow-call threshold to Studio.

## Read the source and the model separately

**Observed calls.** In shard 0, service `S_78126003` has 158,235 records.
The [importer](../../ui/adapters/trace_import.py) excludes 85,698 unresolved
or self observations and 190 observations with 95 conflicting call IDs.
It groups the rest by trace and RPC ID, retaining the earliest start and
longest response. This leaves 67,911 calls across 1,456 traces. Each call
appears at both endpoints. A service's response times cover incoming and
outgoing calls. A time selection includes starts in `[start, end)`.

Try `MS_72494` and trace `T_21915432593`. Of 502 calls, 500 have a matching
parent ID and service. Across the shard selection only 8,723 calls have such
a link. Missing spans and imperfect timing limit causal interpretation.

**Offered traffic.** The [projection](../../ui/adapters/study.py) groups
by caller, destination, call type and interface. Starting with 180 s
windows, it gives busy paths the finest 5, 10, 30 or 60 s windows that
fit the stream limit. Each rate uses the span of active seconds from
first to last, rounded to whole requests per second with a minimum of
one. It splits streams above one million per second. RLab generates
individual arrivals using the built-in traffic patterns. Rounding and
spreading sparse observations alter the offered volume.

**Execution.** Each path is independent. Cache calls from actors that
also receive traffic become direct offers at the cache. Other paths use
one HTTP/1.1 hop, a shared client pool per destination and a 50 ms
timeout. Source protocol labels identify the origin. The model omits
source protocol behavior, trace fanout and retries. The synthetic full
response latency is constant at the receiver's median incoming response
time, clamped to 1–20 ms. A forwarding route includes the call it makes
and uses the same full latency. Each actor has one replica and no queue.

**Sizing.** Multiply each active stream's rate by the response time in
seconds. Sum the demand on each worker group and pool. Use the nearest-rank
95th percentile or maximum over active seconds, round up and add one slot.
Compare both policies under matched arrivals. The [small executable
control](../../ui/test_study_control.py) separates a steady peak from
bursts inside the same interval.
