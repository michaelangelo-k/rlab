# Command line

Build with `cargo build --release --locked`. Put `target/release` on your
PATH. Use `rlab --help` for flags. The [agent guide](agent.md) covers a PR
review and the [timeout exercise](../examples/timeout.md) isolates one deadline.
All files and computation stay local.

| Task | Command after `rlab` |
| --- | --- |
| Inspect the graph | `describe scene.yaml scenarios.yaml --format mermaid` |
| Validate structure and static checks | `run scene.yaml scenarios.yaml invariants.yaml --validate-only --explain` |
| Compare deployments | `run proposed.yaml scenarios.yaml invariants.yaml --baseline-scene scene.yaml --json` |
| Replay one instant | `replay proposed.yaml scenarios.yaml invariants.yaml --baseline-scene scene.yaml --scenario slowdown --at 405ms` |
| Record a selected run | Add `--record new.rlab --bucket 10ms --checkpoint 100ms` |
| Read a saved frame | `inspect new.rlab --at 405ms --trace` |
| Retrieve events | `events new.rlab --target api.submit --limit 20 --json` |
| Chart failure counts | `series new.rlab --metric simulation.failed_requests --bucket 10ms --format vega-lite` |
| Compare saved runs | `compare original.rlab proposed.rlab --json` |
| Query definitions | `capabilities --json` or `metrics --json` |

Select one scenario for recording. For a different member of the study,
copy `calibration.runs[].id` from the report to `--run-id` on run or replay.
An unavailable ID is an error. For deployment ranges see [exploration](exploration.md).

A run exits 0 when checks pass, 1 for observed violations, 2 for invalid
inputs or interrupted execution and 3 for incomplete evidence without a
violation. Inspect the JSON evidence for both gaps and failures. A printed
route table describes the selected run. The decision includes the whole study.
`--json` and `--yaml` return structured results. Keep stdout and stderr separate
when using `--trace`. Queries such as `report` return the saved result with
a successful query exit code. `inputs`, `metadata`, `graph` and `results`
read a recording. `--format csv` is available on series.

If an independent part of the workload lacks a usable timing model, the
route table marks its routes `OMITTED`. Both `replay` and `inspect` list
the exclusions. The JSON `scope` links those partial counts to the selected
run. [Series and events](../reference/metrics.md) carry the same scope.

For saved comparisons, `failed_requests.delta` is the net difference.
Use `new_failures` and `recoveries` for the two directions of change.
A null count means that the comparison could not determine it.
Inspect `window_changes` for individual transitions even if the same
objective failed in both runs. See the [worked example](../architecture/recording.md#comparing-saved-runs).
