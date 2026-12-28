# Running an experiment

## Install the CLI

You need a recent stable Rust toolchain and a C compiler for bundled SQLite.
From the directory containing [Cargo.toml](../../Cargo.toml), run

```bash
cargo install --path . --locked
```

Once `rlab version` prints the installed version, you can
[run the included example](../../README.md#try-it) or supply your own inputs.

## Prepare the inputs

A single experiment combines a [scene](scene.md), a [set of scenarios](scenarios.md)
and [your invariants](invariants.md). Each is a separate YAML or JSON
document. rlab accepts either syntax in each file regardless of its suffix.
The same input checks apply to both. Keys must be strings. Duplicate keys,
nulls, tags and unknown fields are errors. Omit an optional field to request
its default. Each file can contain up to 4 MiB.

Use `rlab version --json` to identify the engine that produced a result.
The input files and recording reader follow the format of the installed
binary. Use the same build when recording and inspecting an experiment.

## Establish a baseline

Run these commands from [`examples/black-friday`](../../examples/black-friday).
The store currently allows up to 12 search replicas. Inspect the checkout
journey, then check whether the configured timeouts and retry budgets make
sense for that deployment.

```sh
rlab describe scene.yaml scenarios.yaml --journey buy --include-pools
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=12 --validate-only
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=12
```

Every `run` checks the configuration before applying the workload. For
example, rlab can tell from the scene alone whether the search replicas
could open more connections than the database allows. Running the workload
then shows whether that deployment actually runs out of connections.

Use `--validate-only` to stop after the configuration checks. The command
returns the findings for each selected scenario without generating traffic.
It rejects recording switches and `--executor`, since neither applies at
this point. A full run writes only to standard output unless you request a
recording. Each scenario starts from a fresh world. Pass `--scenario NAME`
to select one.

## Keep measured timings tied to the original configuration

If you use measured `latency_ms`, rlab needs to know which deployment
produced those observations. Pass that deployment as `--baseline-scene PATH`
when testing a different scene. For example, if you measured the service
before increasing the number of workers, keep those measurements with the
original worker count. Use the proposed worker count in the positional
scene. Otherwise, fitting the observations to the proposed configuration
can hide the effect of the change.

The option applies to `run`, `replay`, `plan` and `explore`. Use the same
baseline for a direct replay as for the original experiment. See
[calibration](../architecture/calibration.md) for the fitting assumptions
and checks on the baseline.

To compare two schedules directly, run these commands from
`examples/calibration`. The zero-based index comes from `calibration.trials`
in the JSON or YAML report. Both commands inspect the tick at which the
first deadline expires. Trial 0 has already returned a response. Trial
4 reaches the deadline before the reply can be processed.

```sh
rlab replay scene.yaml scenarios.yaml invariants.yaml --scenario slowdown --trial 0 --at 110ms --json
rlab replay scene.yaml scenarios.yaml invariants.yaml --scenario slowdown --trial 4 --at 110ms --json
```

Omit `--trial` to replay the execution selected for the main report.
A saved recording contains one execution. Use `inspect` for that execution.

## Choose the executor

Return to [`examples/black-friday`](../../examples/black-friday) for the
remaining commands in this chapter.

```sh
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=12 --validate-only --explain
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=12 --executor reference
```

Add `--explain` to `--validate-only` to see which executor a summary run
would use. When the general scheduler is required, the output identifies
the first reason. A configuration violation returns 1 even if every
observed request succeeds in a full simulation.

The default `--executor auto` chooses an [exact execution plan](../architecture/execution-fidelity.md).
Use `reference` to reproduce a result with the general scheduler. Require
`fanout` for a supported summary workload to measure its cost. An
ineligible forced plan returns 2, including attempts to record with
`--executor fanout`. All recordings and frame queries use the reference
scheduler. The chosen executor adds no fields to the summary.

Each scenario must stay below 10 million live operations and 10 billion
total starts. Each root request and each downstream attempt counts as a
start, including retries and immediate rejections. Other [resource limits](../architecture/execution.md#resource-limits)
can stop the run earlier. An exhausted budget returns exit code 2.

## Test a change

Each point in a [replica sweep](exploration.md) is a fresh deployment.
Inspect its size and assumptions before committing to a large run.

```sh
rlab plan scene.yaml scenarios.yaml invariants.yaml --json
rlab explore scene.yaml scenarios.yaml invariants.yaml --vary search.replicas || test "$?" -eq 1
```

The sweep returns 1. At 13 search replicas the combined pool limits first
exceed database capacity. The first checkout failures occur at 15 replicas.
For a closer look, record the old ceiling and that first failing deployment
with identical traffic. Use a new directory so older evidence stays intact.
The second run deliberately returns 1. In a script that exits on failure,
handle that status explicitly.

```sh
work=$(mktemp -d)
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=12 --record "$work/old.rlab"
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=15 --record "$work/new.rlab" || test "$?" -eq 1
rlab compare "$work/old.rlab" "$work/new.rlab" --yaml
rlab results "$work/new.rlab" --json
```

Check `same_workload` and `same_rules` before attributing differences to
the new deployment. The comparison checks the scenarios and selected
scenario name, and separately checks the user invariants. It normalizes
the order of named declarations. It preserves the order of workload streams
and calls because that order can change which request receives a given draw.
It reports added and removed routes, new and resolved violation keys,
and before, after and delta for request counts and common route metrics.
A violation can persist while its impact changes. Compare the route
failure counts even when the list of new checks is empty.

## Follow one finding back to a frame

```sh
rlab events "$work/new.rlab" --kind connection_limit --limit 3
rlab series "$work/new.rlab" --metric database.open_connections --service catalog --format csv
rlab series "$work/new.rlab" --metric route.rps --route checkout.quote --status failed --bucket 100ms --format vega-lite
rlab inspect "$work/new.rlab" --at 1100ms --trace --json > "$work/frame.json"
rlab replay scene.yaml scenarios.yaml invariants.yaml --replicas search=15 --scenario sale --at 1100ms --json > "$work/reference.json"
cmp "$work/frame.json" "$work/reference.json"
```

The two frame commands return the same document. `replay` starts from
the three inputs at time zero. `inspect` opens a completed recording.
`--trace` prints the checkpoint tick and number of executed ticks to
standard error, leaving the document on standard output unchanged.
The requested time includes that millisecond's completions and deadline
decisions. Use `metadata` to find the exclusive upper bound `end_ms`.
It can exceed the scenario duration while requests drain.

### Recording switches

| Switch | Behavior |
| --- | --- |
| `--record FILE` | Save one scenario. Select it with `--scenario` if necessary. The parent directory must exist. Existing files are never replaced. |
| `--record PREFIX` on `explore` | Save one file per completed configuration, e.g. `trial.0.rlab`. Structured output maps each row to its file. The sweep checks for preexisting destinations first. Files committed before an interruption remain individually usable. |
| `--mode off` | The default without a path. No file or observation buffers. Incompatible with `--record`. |
| `--mode metrics` | Save inputs, checks, results, metrics and grouped events. Queries can combine whole stored buckets. Frame inspection and finer resolutions require checkpoints. |
| `--mode replay` | Default with a recording path. Also save periodic checkpoints. |
| `--mode detailed` | Also save one event per recorded operation transition, including starts and successes. Use this when the identities of individual attempts matter. |
| `--bucket 1s` | Width of stored chart buckets, or requested width on `series`. The default query uses the stored width. The simulation clock always advances in 1 ms steps. |
| `--checkpoint 1s` | Interval between pre-tick checkpoints in replay or detailed mode. The default is one second. Shorter intervals trade file size and write time for shorter seeks. |

Use positive whole durations ending in `ms`, `s` or `m` for intervals.
Time coordinates such as `--at 0ms` can be zero. Recording files contain
the original inputs, including comments. Handle them like the source files.

### Command reference

| Command | Purpose |
| --- | --- |
| `help`, `version` | Show usage or the engine release number. |
| `capabilities [TYPE]`, `metrics` | Discover supported behavior and [series names, units and labels](../reference/metrics.md). |
| `describe SCENE SCENARIOS` | Project the service graph. Select `--scenario`, `--journey` or `--service` and optionally `--expand-replicas`, `--include-pools` and `--replicas NAME=N`. |
| `plan SCENE SCENARIOS INVARIANTS` | Check bounds and compute the number of fixed deployments. |
| `explore SCENE SCENARIOS INVARIANTS` | Execute the planned points. Both support `--vary NAME.replicas`, `--replicas NAME=N`, `--strategy exhaustive\|boundary\|sampled`, `--budget N` and `--seed N`. The seed here selects configurations. |
| `run SCENE SCENARIOS INVARIANTS` | Pin variable replica counts. Use `--validate-only` to run only the configuration checks. |
| `replay SCENE SCENARIOS INVARIANTS` | Pin variable replica counts and supply `--scenario` and `--at`. |
| `metadata FILE`, `inputs FILE` | Read recording metadata, or input text and the resolved fixed scene. |
| `graph FILE` | Show the recorded scenario's resolved graph. Supports the journey, service, pool and expansion switches. Pools are included by default. |
| `report FILE`, `results FILE` | Fetch the original run report or its checks alone. |
| `inspect FILE --at 1s` | Retrieve state at the end of one tick. |
| `events FILE`, `series FILE --metric NAME` | Query [event rows and chart buckets](../reference/metrics.md). |
| `compare BEFORE AFTER` | Compare two recordings. |
| `api --stdio` | Keep a [local session](../reference/rpc.md) open for repeated queries or asynchronous experiments. |

Every command accepts `--json` or `--yaml`, also spelled `--format json`
or `--format yaml`. For `api` these select the framing protocol. For
other commands they return the same data in either encoding, including
an `error` field on invalid requests. The ordinary CLI also offers text.
Use `--format ascii` for diagrams and deployment tables, `--format mermaid`
for diagrams and `--format csv` or `--format vega-lite` for series.
Redirect the last two formats to a file for a separate renderer.

## Automate the decision

| Exit | Meaning |
| --- | --- |
| 0 | All applicable checks passed, or the requested query or plan succeeded. Check `ready` on a plan. Fetching a failed run's report is a successful query. |
| 1 | At least one violation. Inspect `violations` and the affected routes. A complete recording is available if requested. |
| 2 | Invalid input, recording error or aborted execution. Read the error before rerunning. |
| 3 | Insufficient observations or partial exploration without a known violation. Check `insufficient`, incomplete rows and unexplored counts. |

A failed application request only fails the run if a check catches it.
Set a route success objective when availability matters. An agent should
also examine checks that did not apply, the number of requests and the
resolved count of replicas. The [API reference](../reference/api.md)
describes the exact result fields.
