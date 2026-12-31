# RLab manual

Start with [a pull request review](examples/forge.md). The [agent guide](manual/agent.md)
shows how a coding agent maintains the model across changes and decides
which findings to bring back to the engineer.

## Run an experiment

1. Describe [actors and response percentiles](manual/scene.md),
   [traffic and disturbances](manual/scenarios.md) and
   [reliability objectives](manual/invariants.md).
2. Use the [command line](manual/cli.md) or [Studio](manual/studio.md).
   [Explore](manual/exploration.md) ranges of replica counts separately
   from the traffic patterns used for each deployment.
3. Check [how the deployments were matched](architecture/paired-execution.md).
   Trace a specific outcome using [recordings](architecture/recording.md).
   Inspect the [metrics](reference/metrics.md) and the [local API](reference/api.md).

For sampled calls from a trace alongside the simulated graph, see the
[trace adapter](manual/trace-study.md).

## What to try

| Example | Question |
| --- | --- |
| [CI retries](examples/forge.md) | Why does retrying compilation save a release but still break a clone? |
| [Timeout](examples/timeout.md) | How long does a worker keep running after its caller gives up? |
| [Calibration](architecture/calibration.md) | When can several schedules explain the same full response time? |
| [Sale](examples/black-friday.md) | Can scaling search compete with checkout for database sessions? |
| [Cascading failure](examples/cascading-failure.md) | How can a directory slowdown affect callers differently? |
| [Delivery](examples/dinner-rush.md) | Which journeys depend on the same database? |
| [Feed](examples/tail-latency.md) | How do parallel reads affect the page percentile? |
| [Scheduled maintenance](examples/cleanup-schedules.md) | How do background calls compete with foreground traffic? |

## Implementation and evidence

[How RLab runs a simulation](architecture/execution.md) follows a request
from the input files through admission, timeout and replay. See how RLab
[identifies requests](architecture/explicit-inputs.md),
[interpolates percentiles](architecture/curves.md),
[matches traffic](architecture/paired-execution.md) and
[selects an executor](architecture/execution-fidelity.md). Check
[capability coverage](reference/capabilities.md), [actor properties](reference/actors.md)
and [protocol semantics](reference/protocols.md) before interpreting a model.

For [independent calculations](formal/correctness.md), follow the
[specification](formal/specification.md), [proofs](formal/proofs.md) and
[coverage](formal/coverage.md). See the [performance measurements](performance/README.md),
[engineering laws](engineering/LAWS.md), [accepted limitations](engineering/TECHDEBT.md)
and [priorities](engineering/priorities.md).
