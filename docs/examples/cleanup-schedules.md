# Scheduling maintenance

The [scene](../../examples/cleanup-schedules/scene.json) models 394 actors
including a shared permissions database. The [scenario](../../examples/cleanup-schedules/scenarios.json)
runs for 1,801 seconds. It contains 2,737 streams, including scheduled
cleanup. The [invariants](../../examples/cleanup-schedules/invariants.json)
leave built-in checks enabled without adding application objectives.

From `examples/cleanup-schedules` validate the graph and inspect the workload.

```sh
rlab plan scene.json scenarios.json invariants.json --json
rlab plan scene.json delayed.json invariants.json --json
```

The [delayed schedule](../../examples/cleanup-schedules/delayed.json)
changes offered traffic. Compare its session occupancy and failures as
separate experiments. A changed schedule cannot establish a matched
deployment regression. For a matched test keep the schedule fixed and
vary the client pool or database limit in a second scene.

The full schedule is a large stress case. A plan checks deployment count
and input constraints. Inspect the work completed and any omitted runs
in the result before drawing conclusions. For a completed recording, use
[series](../manual/cli.md) to compare `database.open_connections` with
`database.refused` and `simulation.failed_requests` over the same intervals.
