# RLab

**Test how a pull request affects the rest of your distributed system.**

RLab simulates both versions under the same traffic. Your coding agent
can trace a new failure across services, identify the shared resource
that caused it and test a fix before you merge.

[Agent guide](docs/manual/agent.md) · [Example](docs/examples/forge.md) · [Studio](docs/manual/studio.md) · [Manual](docs/README.md)

![RLab Studio highlights the failed clone in a Git hosting system with 111 HTTP services, 13 databases and 160 links.](docs/images/forge.png)

## What can the agent check?

- **Retries** — Does a slow dependency overload healthy services when callers retry?
- **Scaling** — How many replicas can share the same database before connections run out?
- **Deadlines** — Which downstream calls keep occupying workers after the caller gives up?

## What a review looks like

**A PR cuts failures from six to two. Would you merge it?**

A Git hosting platform sometimes fails to start CI builds when a query
for a pipeline template stalls. The PR retries the planning request once.
All six build requests recover. Now a release and a clone fail.

The agent replays 16 requests across 111 HTTP services and 13 databases.
Each of eight workflows reaches seven nested HTTP calls and a database query.
The table shows how many requests succeed in the first Steady run.

| Change | CI | Releases | Clones |
| --- | --- | --- | --- |
| Original | 1/7 | 2/2 | 2/2 |
| Retry planning | 7/7 | 1/2 | 1/2 |
| Retry compilation only | 7/7 | 2/2 | 1/2 |
| Also limit CI tree reads | 7/7 | 2/2 | 2/2 |

### Why does the release fail?

Planning checks signatures in parallel with compilation. By the time the
template query times out, verification has already succeeded. Retrying
the whole plan repeats six key lookups.

Those lookups, a push and a package install occupy all eight workers
on the key service. Release signing has to wait and misses its deadline.

![At 65 ms Studio shows eight busy key workers and one queued request. The signing call times out at 81 ms.](docs/images/signing.png)

### Why does the clone still fail?

Retrying just the compiler saves the release. But every recovered build
needs a workspace. Six CI checkouts, a code review, a search and a fork
migration occupy all nine workers on the Git pack index.

The clone needs the same index. Its tree walker reads the root object,
then times out waiting for the index bitmap. The clone fails.

![Studio traces the clone through five HTTP calls to a pack index timeout. The preceding root lookup succeeds.](docs/images/clone.png)

**The agent recommends retrying compilation and limiting CI to one
connection for tree reads.** Five builds now wait inside CI. The slowest
dispatch takes 202 ms instead of 112 ms, within its 550 ms budget.
All 16 requests succeed.

[Reproduce the review](docs/examples/forge.md) · [Trace all eight journeys](docs/examples/forge.md#eight-journeys) · [Check all 111 services](docs/examples/forge.md#does-every-service-affect-a-request) · [Model](examples/forge/)

## How it fits into code review

> Review this PR against our RLab model. Which requests improve? Which
> regress? Show me the first failure and test a change that preserves the benefit.

The agent builds the model once and updates it alongside the services and
infrastructure. Three versioned files describe the [deployment](docs/manual/scene.md),
[traffic and call paths](docs/manual/scenarios.md) and [reliability objectives](docs/manual/invariants.md).

The agent runs the [CLI](docs/manual/cli.md) or [local API](docs/reference/api.md)
and brings the evidence back to the PR. You decide what to ship.

RLab is a research preview. This synthetic example deliberately overlaps
eight workflows. The [full study](docs/examples/forge.md#what-the-study-covers)
shows how sensitive the result is to timing. Simulation results depend on the
[modeled behavior](docs/reference/protocols.md) and input measurements.
