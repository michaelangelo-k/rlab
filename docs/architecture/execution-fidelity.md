# Which requests can rlab stop tracking?

An HTTP handler sends a request to each of 100 services and waits for all
of them. We can calculate its completion time as soon as we know how long
each of **its own** calls will take, provided no later event can alter that
outcome. This distinction lets rlab process a billion starts without
keeping a billion request records. If a timeout could cancel one of the
calls, the executor has to remember which calls belong to that handler.

## Execution paths

The [application layer](../../src/api.rs) uses the same planner
for CLI and local API requests. The general executor retains each
live operation. The specialized executor represents future completions
as counts grouped by route and tick. The planner can choose that
representation only if it preserves the entire requested report.
Both executors include the [static checks](../../src/invariant.rs)
and use the same route names, seeded draws and exit codes.

```mermaid
sequenceDiagram
    participant A as Agent
    participant S as api::Study
    participant I as invariant
    participant P as fanout::compile
    participant W as world
    A->>S: run --validate-only --explain
    S->>I: Check capacity and time budgets
    I-->>S: Reservations and violations
    S->>P: Is an exact summary possible?
    P-->>S: Executor or first exclusion
    S-->>A: Configuration result without traffic
    A->>S: run with the same documents
    alt Recording, replay or explicit reference
        S->>W: Advance the world in 1 ms ticks
        W-->>S: Report and requested observations
    else Summary
        S->>P: Check every eligibility condition
        alt Eligible
            S->>P: Plan.run, sample each admitted branch
            P-->>S: Report after drain
        else Automatic selection
            S->>W: Execute full request lifecycles
            W-->>S: Report after drain
        else Forced fanout
            S-->>A: Invalid request with reason
        end
    end
    S-->>A: Result or explicit error
```

Use `rlab run --validate-only` for a configuration check in CI. For
example, search and checkout together can exceed their database limit
at 13 search replicas, even though the first refusal occurs at 15 under
the test workload. Use `plan` for ranges.
Use `run` or `explore` to determine the observed effects. A configuration
violation remains in the report even when no request fails. An invalid
document or exhausted execution budget ends the command with exit 2.
See the [CLI contract](../manual/cli.md) and [Black Friday example](../examples/black-friday.md).

## When the summary path applies

Measured response times require [calibration](calibration.md) with
the general executor. For explicit local work the
[planner](../../src/world/fanout.rs) checks one fixed-rate stream
without an external deadline, one HTTP route and replica per service,
and one unconditional immediate call from the root to each distinct
leaf. Work must be positive, the HTTP responses successful and the
per-attempt timeout strictly above the maximum service time. There can
be no network delay, retry, event, queue, pool maintenance, user objective
or custom pool pressure threshold. A conservative bound must rule out
worker pressure, any rejection after the first pool and a calendar larger
than one million cells per array across routes. The planner also requires
a bound below 500,000 live operations to preserve the [timer cleanup
bound](../formal/proofs.md#reclaiming-a-stale-timer). A larger bound
sends automatic execution to the general scheduler, which enforces its
own [resource limits](execution.md#resource-limits).

The first pool can reject. A rejection terminates that root before any
other call starts. Once admitted, the sampled sibling durations determine
when the parent finishes. A circular array per route counts releases due
on each tick. A second array counts successful latencies. The [derivation](../formal/proofs.md#exact-fanout-summaries)
accounts for short-lived failures and the peak inside the tick. Time grows
with sampled calls plus ticks times routes. Storage grows with routes times
maximum duration, independently of how many requests have already finished.

The default `--executor auto` selects once per scenario. A runtime error
never triggers a hidden second run. Force `reference` for an independent
execution of the scheduler. Force `fanout` to make loss of eligibility an
error. Neither selection changes precision. Recording always uses the
reference scheduler because the calendar discards the identities needed
for [inspection](recording.md). The [measurements](../performance/README.md)
separate summary and recording costs.

## What a faster executor must preserve

Suppose a parent waits for two responses and fails if either response
is slow. In a run of 1,000 requests, both dependencies have 500 slow
responses. If the slow responses always coincide, 500 parents fail.
If the slow responses occur on disjoint requests, all 1,000 fail.
Each dependency has exactly the same histogram in both cases.

This is why the executor samples the branches of **one parent**
before aggregating their completion times. It must preserve the
assignment of slow calls to parents. The
[execution tests](../../tests/execution.rs) compare complete summary
bytes against the reference executor, including failures under
contention. The [measurement notes](../performance/execution-probes.md)
separate what those checks establish from assumptions about real traffic.

## Separating executor correctness from model fit

If both executors agree and the modeled correlation is wrong, both
can still produce an unhelpful prediction. Varying the random seed tests
run-to-run variation within an assumption. Varying the [curve](curves.md)
or [timing hypothesis](calibration.md) tests the assumption itself.
When one plausible fit changes the verdict, the relevant result is the
set of conditions under which the failure occurs. Record those conditions
and identify the measurement that would distinguish the fits.

## Cache behavior

rlab has no response cache, request-key distribution or
coalescing. A model requesting them fails during parsing. The lifetime
of a DNS answer is a separate discovery setting. The [historical key
order example](../performance/execution-probes.md#key-order) explains
why a single hit ratio cannot support a cache-sizing decision.
