# How an agent reviews a change with RLab

> Review this PR against our RLab model. What improves? Which other
> journeys could get worse? If you find a regression, show me one
> affected request and test a change that preserves the benefit.

The coding agent maintains the model, runs RLab locally and explains the
result in the review. The engineer decides what to ship. The agent reads
the system's source and configuration and edits the model files directly.

## Establish the model once

Start at the entry point of a request or job. Follow each network call through the code
and deployment configuration to the resources it occupies. Then work
backwards from those resources. Who else uses the same worker, client
pool or database sessions? Include those journeys, even if the PR never
touches their code. A client that keeps connections open can matter
even when it sends no traffic.

Keep three versioned inputs alongside the system they describe.

| Input | What the agent maintains | When to revisit it |
| --- | --- | --- |
| [Scene](scene.md) | Replicas, routes, worker limits, queues, connections, deadlines and receiver response percentiles | Deployment, client policy or measured performance changes |
| [Scenarios](scenarios.md) | Call paths, fanout, prerequisites, competing demand and disturbances | A branch, dependency, traffic mix or operating condition changes |
| [Invariants](invariants.md) | Which journeys must succeed, how quickly and over which windows | The service objective changes |

Keep stable IDs across renames. Beside the files, record the sources of
consequential values and label assumptions. A receiver's response
time includes waiting for its dependencies. Adding their percentiles
again can manufacture a slowdown. [Calibration](../architecture/calibration.md)
can retain several explanations for the same measurements.

## Review the next diff

1. Recover the model at the PR base. Check it against the corresponding
   code and configuration. Correct existing drift separately so it cannot
   masquerade as an effect of the PR.
2. Trace the diff through the model. For a scene change, keep the original
   scene fixed and apply just the proposed edits to a working copy. Run
   both with the same scenarios and objectives. If the PR changes the
   call graph itself, remember that `--baseline-scene` shares one scenario
   file across both sides. Run different graphs separately and explain
   what changed. A new objective or workload cannot establish a recovery.
3. Inspect the [paired comparison](../architecture/paired-execution.md).
   Check each affected journey, including new failures and recoveries
   hidden by a flat total. Check which windows regressed, which runs
   lacked evidence and whether the conclusion depends on a timing model.
4. If a request newly fails, [replay](../architecture/recording.md) it.
   Follow it to the resource or deadline that stopped it. Change one
   suspected cause and rerun against the same base. Check that the
   alternative still achieves the PR's purpose and who pays for it.
5. Report the recommendation, the conditions behind it, affected requests
   out of total requests, and what the control ruled out. Separate the
   selected run from the whole study. Keep the accepted model edits with
   the service change. Discard rejected variants from the current model.

Keep private inputs and recordings local. A recording contains the input
text. Retain the engine version and inputs needed to reproduce a finding.

## When a passing run leaves the decision open

Suppose a PR cuts an attempt timeout from 20 ms to 10 ms. The last
measurement is p99 at 4 ms. In this example the two [extrapolations](../architecture/calibration.md#how-a-fit-is-constructed)
end at 4 and 8 ms. Neither tests a 15 ms receiver response. Repeating
those runs with different arrival times cannot fill that measurement gap.

Read `calibration.timeout_bounds` in the [JSON report](cli.md).
For the 10 ms threshold, `response_at_or_after_ppm: [0, 10000]`
means the supplied percentiles allow anywhere from zero to one percent
of receiver responses to take at least 10 ms. This range describes
receiver time alone. Pool acquisition and outbound transit also spend
the caller's budget. Retries can hide a late attempt from a customer.

For a single required call with no retry, pool wait, transit delay or
tighter parent deadline, the decisive measurement is the fraction of
responses in **[10, 20) ms**.
Those calls would newly time out. At 20 ms the old deadline already
expires. If the fraction is unknown, try a plausible tail consistent
with the measurements in **both** deployments and label it as a
sensitivity test. If the recommendation changes, say so and request
that histogram slice. Report a simulated failure separately from any
uncertainty about how often it occurs in production.
