# Local API

Start `rlab api --stdio --json`. From [examples/timeout](../../examples/timeout)
send these four newline-delimited requests. The third returns 1,000 requests
in the selected Steady run. The fourth shows the state at 405 ms.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"system.version","params":{}}
{"jsonrpc":"2.0","id":2,"method":"model.validate","params":{"scene":"scene.yaml","scenarios":"scenarios.yaml","invariants":"invariants.yaml"}}
{"jsonrpc":"2.0","id":3,"method":"experiment.run","params":{"scene":"scene.yaml","scenarios":"scenarios.yaml","invariants":"invariants.yaml","record":"original.rlab"}}
{"jsonrpc":"2.0","id":4,"method":"simulation.inspect","params":{"path":"original.rlab","at_ms":405}}
```

Every success carries `result.code` and `result.data`. A violation is a
successful experiment with code 1. Unknown parameters and invalid inputs
produce an RPC error. Paths are local to the RLab process. Use inline objects
instead of paths when appropriate. Keep inputs and recordings private.

| Methods | Parameters and result |
| --- | --- |
| `system.version`, `system.capabilities`, `system.schema`, `metrics.list` | Engine release, capability registry, authoring schema and available metrics. |
| `model.describe` | `scene`, `scenarios` and optional selections for graph exploration. |
| `model.validate` | Three documents plus optional `explain` for plan eligibility. |
| `experiment.run` | Three documents. Add `baseline_scene` to compare an original deployment, `scenario` to select by name, `run_id` to select a member and `record` for a new file. |
| `experiment.plan`, `experiment.explore` | [Deployment grid](../manual/exploration.md). Use `replicas` and `vary` arrays of strings, `strategy` and integer `budget`. |
| `simulation.replay` | Repeat the experiment inputs and use `scenario` and `at_ms` to retrieve a frame. |
| `recording.open`, `recording.close` | Select a `path` once for subsequent reads, or release it. |
| `recording.metadata`, `recording.inputs`, `recording.report`, `recording.describe`, `invariants.results` | Read the selected recording or pass `path`. |
| `metrics.query`, `events.query` | [Time series and request events](metrics.md). |
| `simulation.inspect` | Read saved state at `at_ms`. |
| `request.inspect` | Pass the event's `logical_operation` and `kind`. Returns the root, child attempts, span and events. |
| `experiments.compare` | Compare a recording with `other`. Inspect matching and objective evidence before interpreting a delta. |

Run, replay and inspection requests accept the same time units as the CLI.
For `at_ms`, `from_ms`, `to_ms`, `checkpoint_ms` and `bucket_ms` use a number
of milliseconds or a duration string. Use the logical operation identifier
for a request even when two timestamps look identical. See [transport](rpc.md).

On partial runs, reports, frames, metric queries, event queries and request
inspections include [traffic scope](metrics.md). `scope.run_id` identifies
the selected run. The report flags each excluded route with `omitted: true`.
Its zero counters record how much the simulator executed. Use only included
routes to evaluate demand. A successful query may return partial results.
