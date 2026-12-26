# Using rlab from an agent or a frontend

A reviewer can ask which checkout calls failed and which clients held
the database connections at that instant. An agent needs the same
information to decide whether to flag a proposed change. Both can run
a local `rlab` binary and consume its structured results. The simulator
owns the interpretation of a timer, a status and a chart bucket. The
client owns the layout, controls and presentation.

For a single request, use the [CLI](../manual/cli.md) with `--json` or
`--yaml`. For repeated queries, launch `rlab api --stdio` as a child
process. See the [RPC transport](rpc.md) for framing, errors, asynchronous
jobs, progress, cancellation and YAML examples. The binary has no network
listener. It operates on the local files available to the invoking user.

## Inspect a run

The [CLI example](../manual/cli.md#test-a-change) saves the proposed
deployment's recording as `$work/new.rlab`. Start `rlab api --stdio` in
that directory and send all six requests to the same process so that
the queries use the recording opened by the second call.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"system.version"}
{"jsonrpc":"2.0","id":2,"method":"recording.open","params":{"path":"new.rlab"}}
{"jsonrpc":"2.0","id":3,"method":"recording.describe","params":{"service":"catalog"}}
{"jsonrpc":"2.0","id":4,"method":"metrics.query","params":{"metric":"database.open_connections","service":"catalog","from_ms":1000,"to_ms":1020,"bucket_ms":1}}
{"jsonrpc":"2.0","id":5,"method":"events.query","params":{"kind":"connection_limit","limit":1}}
{"jsonrpc":"2.0","id":6,"method":"simulation.inspect","params":{"at_ms":1015}}
```

The first reply identifies the running binary in `result.data.engine`.
In the proposed 15-replica run, the fifth call finds four
refusals at 1,015 ms. A client can take `events[0].tick_ms` directly
into the sixth call. The reply contains both the occupancy at that tick
and the outcome counts accumulated through it.

Each successful RPC reply contains `result.code` and `result.data`.
The code has the same meaning as a [CLI exit](../manual/cli.md#automate-the-decision).
The data is the CLI's JSON or YAML payload, without human formatting.
A failed invariant produces a successful RPC reply with code 1. A bad
parameter or an unreadable recording produces an RPC error.

## Method inventory

Parameters use the names below. Omit unused keys. The three model
parameters, `scene`, `scenarios` and `invariants`, each accept a path
string or a mapping containing that document. A path is relative to the
child process. Durations in method parameters are unsigned integer
milliseconds. Path and inline inputs follow the same [scene](../manual/scene.md),
[scenarios](../manual/scenarios.md) and [invariants](../manual/invariants.md)
rules.

| Method | Parameters | Returned data |
| --- | --- | --- |
| `system.version` | None | `engine`, the release identifier of the binary. |
| `system.capabilities` | Optional `group` | [Supported IDs grouped by type](capabilities.md). |
| `metrics.list` | None | Array of metric names, kinds, units and labels. |
| `model.describe` | `scene`, `scenarios`. Optional `scenario`, `journey`, `service`, `replicas`, `expand_replicas`, `include_pools` | [Graph](../manual/exploration.md#inspect-the-connections-first). |
| `model.validate` | All three documents, optional `scenario`, `replicas` and `explain` | Array of `scenario` and `configuration` check results. Set `explain: true` for the `execution` plan and fallback reason. |
| `experiment.plan` | All three documents, deployment parameters and optional `scenario` | Axes, cardinality, capacity bounds, `worst_case_configuration` and `ready`. |
| `experiment.explore` | Plan parameters, optional recording parameters and `async` | [Coverage, statuses and per-configuration reports](../manual/exploration.md). |
| `experiment.run` | All three documents, optional `scenario`, `replicas`, `executor` (`auto`, `reference` or `fanout`), recording parameters and `async` | Array of scenario reports. |
| `simulation.replay` | All three documents, `scenario`, `at_ms` and optional `replicas` and `trial` | Array with one report including the frame, reconstructed from zero. |
| `recording.open` | `path` | Select the file for this session and return its metadata. |
| `recording.close` | None | Release the handle and return `closed: true`. |

For measured inputs, use the [calibration block](../manual/scenarios.md#calibrating-measured-requests)
in the scenarios document. Use `baseline_scene` on `model.validate`, `experiment.run`,
`experiment.plan`, `experiment.explore` or `simulation.replay` when
the measurements describe a different deployment. The CLI equivalent
is `--baseline-scene`.

Supply `replicas` as an array of assignments such as `["search=15"]`.
The other deployment parameters are `vary` (an ordered array such as
`["search.replicas"]`), `strategy`, `budget` and `seed`. See the
[deployment manual](../manual/exploration.md) for combinations. A simulation
uses the scenario seed even when the sampling strategy uses a different seed.

Recording parameters are `record` (output file or sweep prefix), `mode`,
`bucket_ms` and `checkpoint_ms`. See the
[recording switches](../manual/cli.md#recording-switches). A single file
contains one scenario at one fixed deployment.

### Query methods

Each query can supply `path` to read a specific file. Otherwise it uses
the session's open recording. Supplying a path for one call leaves the
session selection unchanged.

| Method | Further parameters | Returned data |
| --- | --- | --- |
| `recording.metadata` | None | Engine, fingerprint, scenario and seed, mode, workload duration, exclusive `end_ms`, bucket and checkpoint intervals, checkpoint and event counts. |
| `recording.inputs` | None | Original `scene`, fixed `resolved` scene, `scenarios`, `invariants` as strings, and selected `scenario`. Inline mappings are stored as JSON text. A calibrated run may also include the original `baseline_scene` and the selected `timing` fit. |
| `recording.describe` | Optional `journey`, `service`, `expand_replicas`, `include_pools` | Graph for the fixed deployment in the recording. |
| `recording.report` | None | The completed run's report array. |
| `invariants.results` | None | Final checks including configuration and window decisions. |
| `metrics.query` | `metric`, optional `service`, `replica`, `destination`, `protocol`, `route`, `status`, `from_ms`, `to_ms`, `bucket_ms` | [Points with label dimensions](metrics.md) and their source. |
| `events.query` | Optional `kind`, `target`, `root`, `failures_only`, `from_ms`, `to_ms`, `limit`, `offset` | [Event rows](metrics.md#event-rows) and next offset. |
| `request.inspect` | `tick_ms`, `target`, `kind`, `operation`, `root` from one failure row | [One replayed request](#follow-a-failure) with parent links, attempts and events. Requires replay or detailed mode. |
| `simulation.inspect` | `at_ms` | The same frame document as `simulation.replay`. Requires a replay or detailed recording. |
| `experiments.compare` | `other`, the second path | The [comparison](../manual/cli.md#test-a-change) of the two recordings. |

Use `failures_only: true` to restrict `events.query` to failure outcomes,
including cancellation, downstream errors, HTTP 4xx and 5xx responses and
database connection refusals. It defaults to false. On a detailed recording,
take the numeric `root` from an event and query again with that `root` alone
to see the request's operations, including starts and successful outcomes.
Grouped and metrics-only recordings reject the root filter. All filters
apply together before the offset and limit. Keep the filters unchanged
when following `next_offset`.

### Follow a failure

Select one row from `events.query` with `failures_only: true`. Copy its five
identifying fields into `request.inspect`, omitting `count`. Use the same
recording. The engine checks all five fields together and requires the
failure to occur again during replay.

For the [store example](#inspect-a-run), the fifth call supplies this
failure. Send the next line to the same process.

```jsonl
{"jsonrpc":"2.0","id":7,"method":"request.inspect","params":{"tick_ms":1015,"target":"catalog.price","kind":"connection_limit","operation":153451,"root":153307}}
```

Checkout 153307 called `catalog.price` in operation 153451. The database
refused the connection and checkout failed in the same millisecond.
The response follows the first of four refusals.

The reply describes the external request that contained the selected
operation. The selected operation can fail even if the request eventually
succeeds on a retry.

| Field | Meaning |
| --- | --- |
| `group_count` | Number of failures in the original row. A grouped row identifies the first operation only. Several attempts from one caller can count toward this total. |
| `requests` | Operations in launch order. Each has an `id`, a `parent` operation ID (null at ingress) and a one-based `attempt`. Retries get new IDs. |
| `events` | Individual [event rows](metrics.md#event-rows) in execution order with `count: 1`. Join `operation` to `requests[].id`. A refusal can occur in the same tick as launch. |
| `from_ms`, `to_ms` | Replay interval, from the restored checkpoint to the exclusive end of the last tick processed. Use event timestamps for the request's own timing. Detached work can outlive the caller's reply. |

Inspection reads at most 64 checkpoints and runs at most 10,000 ticks,
including the interval before the request starts. The result can contain
up to 10,000 events. A missing checkpoint, an unmatched failure or a
limit that prevents complete replay returns an error. Keep the original
failure visible in that case.

## Read a report

The array contains one entry per selected scenario. Each entry has the
scenario name and seed, `tick_ms`, external `requests` and
`failed_requests`, all `operations` including retries, `peak_live_operations`,
and `peak_connections` per database replica. `operation_ms` sums the
physical lifetimes of operations that have ended. `occupancy_ms` integrates
the live count through the current tick. The two agree after drain.

`routes` maps qualified names to attempts, completed caller outcomes,
failures, `reasons`, successful `p99_ms`, detached counts and total
`detached_ms` observed at release. A timeout ends the caller's wait.
Work may still be active on the receiver. Null p99 means no successful
outcome has been measured.

For databases the report also includes `database_capacity` with the
configured client counts and pool sizes, minimums, ceiling, server
limits and placement exposure. Compare [deployment bounds](../manual/exploration.md)
with observed `peak_connections` and refused attempts.

A check result has `violations` keyed by name, `occurrences`,
`inapplicable` and `insufficient`. Each violation carries an occurrence
count, evidence, `first_ms` and, for window checks, `window_end_ms`.
Use `first_ms` to seek to an observable decision. A null time means
the issue is in configuration and requires no simulated event.

Frame queries add `snapshot`. Its `actors` map is keyed by replica,
with worker usage, queue depth, open sessions and outgoing pool state.
Pools include lease counts, idle sessions per destination, wait order,
retirement and warm-up counters and routing state. `requests` lists live
operations with root and parent IDs, route, replica, state, deadlines,
attempt number, blocking prerequisites and cancellation details. `changes`
is a sample of up to twelve failed outcomes on the selected tick. Use
`events.query` for counts. A frame's checks reflect evidence available
through that tick, while `invariants.results` covers the complete run.

## Read calibration evidence

A summary with measured routes includes `calibration`. For example,
the [two-scenario model](../../examples/calibration) has a healthy
baseline and a slowdown that adds 20 ms to a dependency. The command
below returns one trial per assumption and seed. Run it from
`examples/calibration` with `jq` on your path.

```sh
rlab run scene.yaml scenarios.yaml invariants.yaml --scenario slowdown --json |
  jq '.[0].calibration as $e |
      $e.trials[] |
      {lead: $e.models[.model].assumptions.lead_percent,
       seed, baseline_failed_requests, failed_requests, introduced}'
```

All four timing assumptions fit the baseline. During the slowdown the
0% and 45% cases pass. In the 50% and 100% cases, all 1,000 requests
reach their deadline under both seeds. The API classifies the deadline
violation as `conditional_vulnerability`. These are four deliberate
assumptions about unobserved timing. Their relative frequency cannot
estimate an outage probability.

| Field in `calibration` | Interpretation |
| --- | --- |
| `baseline` | Scenario whose workload and call graph supplied the calibration conditions. |
| `models` | Compatible fits with their assumptions, pass counts, per-route checks and `fit_id`. Each check gives the measurement boundary, sample counts, timeout bounds in parts per million and observed versus reconstructed percentiles. |
| `rejected` | Assumptions that failed to match the supplied observations, with the reason for each rejection. |
| `trials` | Pairs of baseline and proposed runs. `model` indexes `models`. Each pair shares a seed. Read the failure counts, candidate violations and the keys introduced or resolved relative to the baseline. |
| `selected_trial` | Zero-based index of the trial represented by the main report. The chosen execution also supplies the recording. A null selection means no execution could be fitted. |
| `by_invariant` | Per-check distinction between a configured conflict, failure under all compatible trials and failure under some trials. |
| `classification` | Overall judgment. Read the individual checks when several types of failure coexist. |
| `untested_models` | Number of additional mixed schedules excluded by the trial budget. A positive count makes coverage incomplete. |
| `unknown_trials` | Counts by finding of trials without evidence to decide whether that finding passed. |
| `next_measurement` | A suggested observation when the available evidence cannot settle the result. |

To audit a fit, follow `selected_trial` to `trials[i].model`, then
inspect `models[model].checks` for the relevant route. Each `anchors`
entry holds the percentile rank in parts per million, the supplied
duration in milliseconds and the corresponding simulated duration.
`retained` gives the number of samples used for that comparison.
`observations` counts observations before sampling. The
`censored` count identifies observations bounded by a timeout.

The `fallback_curve` on each hypothesis applies only to sparse profiles
without an explicit curve. Each route check exposes its effective
`curve`, null for a scalar or empirical histogram. A non-null
`queue_work_ms` means the fitted queue reproduced the histogram with
constant service. The `required_floor_ms` value gives the smallest
observed sum of included wait and required downstream work.

An introduced finding requires a baseline with sufficient evidence for that key.
Check `baseline_insufficient` and `insufficient` in each trial before
interpreting the absence of an introduced or resolved finding.

A `configuration_violation` can be detected without executing traffic.
A `consistent_failure` holds across the tested trials. A
`conditional_vulnerability` appears in a subset. With
`insufficient_evidence`, inspect rejected fits and the sample requirements
of each objective. A report without any compatible model has zero
simulated requests and no frame to inspect. `no_violation_observed`
covers the tested conditions only.

When comparing recordings, `insufficient.before` and `insufficient.after`
list evidence gaps. A missing latency objective with zero successful
samples cannot establish that its earlier violation was resolved.
`same_fit` compares the selected fit IDs.
Two uncalibrated recordings also yield `same_fit: true`. Inspect
`same_workload` and `same_rules` separately. Counts from different
seeds or different timing assumptions can diverge even with identical
resource limits.
