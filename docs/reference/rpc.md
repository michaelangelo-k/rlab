# Calling rlab over standard input

A frontend can start a local `rlab api --stdio` process and keep its pipes
open while the user explores a recording. The same [application
methods](api.md) serve the ordinary CLI. The process owns the open recording
and any running experiment. Paths resolve in its working directory. Give the
process a trusted local input stream since callers can read input files and
create recordings under that account.

## Frame the request

The default format is JSON-RPC 2.0. Write one JSON object per line, including
the final newline. The process flushes each response to standard output as
one line. The `jsonrpc` field identifies the transport protocol. Ask for
`system.version` to read the engine release number in `result.data.engine`.

```json
{"jsonrpc":"2.0","id":1,"method":"system.version"}
```

A response repeats the request ID. `result.code` carries the same meaning as
the CLI exit code and `result.data` contains its structured payload. A failed
invariant returns a result with code 1, so the client can show the evidence.
Malformed requests and execution errors return `error.code` and
`error.message`. The process can then accept another request.

Use named parameters. A plain string for `scene`, `scenarios` or `invariants`
names a local file. A mapping at any of those keys supplies its contents
inline. Send durations as integer milliseconds, for example `at_ms: 459`.
Omit `params` for methods that take no arguments.

Call `model.validate` for the configuration checks performed by
`rlab run --validate-only`. Use `explain: true` to see the execution plan.
To run the checks and then simulate traffic, call `experiment.run` once.
Both methods accept the same scene, scenarios and invariants.

For [calibration](../architecture/calibration.md), pass the original
deployment as `baseline_scene` and the proposed deployment as `scene`.
The corresponding CLI option is `--baseline-scene PATH`. Keep that
baseline fixed across planning, exploration, simulation and replay.
`simulation.replay` also accepts `trial`, the zero-based index from the
[calibration evidence](api.md#read-calibration-evidence). Omitting it
replays the selected execution.

To inspect the store's `buy` journey, start `rlab api --stdio --yaml` in
[`examples/black-friday`](../../examples/black-friday). Each YAML request
and response starts with a line containing only `---` and ends with a line
containing only `...`. Quote the protocol version so it stays a string.

```yaml
---
jsonrpc: "2.0"
id: 1
method: model.describe
params:
  scene: scene.yaml
  scenarios: scenarios.yaml
  journey: buy
  include_pools: true
...
```

Both transports reject duplicate keys and cap request frames at 16 MiB.
Individual model files retain their 4 MiB limit. Send a distinct string or
integer ID with each request that needs a reply. Omitting `id` makes a
notification. Notifications produce no reply and cannot launch a background
job or collect its result. Batches of 1 through 16 requests run in order.
A batch omits replies to notifications. After replies in a batch exceed
64 MiB combined, any remaining requests are skipped. Send large queries
individually.

## Step through a recorded run

Start `rlab api --stdio` in [`tests/fixtures/chain`](../../tests/fixtures/chain)
and send all five requests to that process. Use a fresh output filename for
each experiment. In this example, `experiment.run` returns code 1 because the combined pricing
and payment calls exceed checkout's deadline during the slowdown. The
recording is still available for inspection.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"experiment.run","params":{"scene":"scene.yaml","scenarios":"scenarios.yaml","invariants":"invariants.yaml","record":"checkout.rlab","checkpoint_ms":200}}
{"jsonrpc":"2.0","id":2,"method":"recording.open","params":{"path":"checkout.rlab"}}
{"jsonrpc":"2.0","id":3,"method":"simulation.inspect","params":{"at_ms":459}}
{"jsonrpc":"2.0","id":4,"method":"invariants.results"}
{"jsonrpc":"2.0","id":5,"method":"recording.close"}
```

`recording.open` selects the recording for later queries in this session.
You can also pass a `path` to an individual query without changing the open
recording. The [RPC tests](../../tests/rpc.rs) compare the complete frame
at 459 ms with a fresh `simulation.replay` using the input files.

## Keep the frontend responsive

Synchronous calls finish before the server reads the next frame. Add
`"async":true` to `experiment.run` or `experiment.explore` to receive a
handle immediately. Start a fresh `rlab api --stdio` process in
[`examples/black-friday`](../../examples/black-friday) and submit the following request.

```json
{"jsonrpc":"2.0","id":"start","method":"experiment.explore","params":{"scene":"scene.yaml","scenarios":"scenarios.yaml","invariants":"invariants.yaml","async":true}}
```

Each request has its own `id`. Both requests below refer to the same job
using the number the server returned in `result.data.job`, here assumed to be 1.
The first checks progress. The second waits for the sweep to finish before
collecting its result. To keep the session responsive, you can instead poll
`job.status` until the state is `finished` and then call `job.result`.

```jsonl
{"jsonrpc":"2.0","id":"progress","method":"job.status","params":{"job":1}}
{"jsonrpc":"2.0","id":"collect","method":"job.result","params":{"job":1,"wait":true}}
```

| Method | Effect |
| --- | --- |
| `job.status` or `experiment.progress` | Read `state` (`running`, `cancelling` or `finished`), `completed` and `total` configurations, and the current simulation `tick_ms`. Total can start at zero while the plan is being prepared. The tick resets between scenarios or configurations. |
| `job.cancel` or `experiment.cancel` | Request cooperative cancellation. Work stops at the next cancellation check. A job that already finished retains its result. |
| `job.result` | Collect the ordinary experiment result or its error once. If work is pending the server returns −32003 and keeps the job. Set `wait: true` to block the session until it finishes. |

The server holds one job until its result has been collected, including
when cancellation was requested. You can query an existing recording
during that time. A job uses a separate worker session and does not change
the selected recording. Closing standard input requests cancellation and
joins outstanding work. Already completed recordings remain on disk.

## Errors

| Code | Meaning |
| --- | --- |
| −32700 | Invalid frame, parse failure, duplicate key or oversized request |
| −32600 | Invalid request or batch |
| −32601 | Unknown method |
| −32602 | Invalid parameters, input file or rejected execution |
| −32603 | Worker startup or internal failure |
| −32001 | Another job still needs to be collected |
| −32002 | Unknown or already consumed job |
| −32003 | Result pending |
| −32004 | Job cancelled |
| −32005 | Batch reply budget exhausted |
