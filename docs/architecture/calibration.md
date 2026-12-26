# Calibrating inclusive response times

An API has a measured duration of 100 ms, including one required 80 ms
dependency. The 20 ms difference is how much time the API can spend
outside that call. It does not tell us when the API dispatches it.
If the dependency gets 20 ms slower, the API can finish in 100 ms or
take 120 ms. With a 110 ms deadline that distinction changes whether
a user gets a response.

The [runnable experiment](../../examples/calibration) isolates this
ambiguity. The API has 240 workers, the dependency has 200 and their
connection pool has 200 slots. One new request starts per millisecond.
This leaves enough headroom to distinguish dispatch timing from queueing.

| Dispatch after admission | Baseline finish | Finish if allowed to complete after slowdown | Requests that time out per seed |
| ---: | ---: | ---: | ---: |
| 0 ms | 100 ms | 100 ms | 0 / 1,000 |
| 9 ms | 100 ms | 109 ms | 0 / 1,000 |
| 10 ms | 100 ms | 110 ms | 1,000 / 1,000 |
| 20 ms | 100 ms | 120 ms | 1,000 / 1,000 |

The kernel processes deadline timers before replies on the same tick.
Measuring the time from admission to dispatch would distinguish these
explanations. Repeating the simulation with more seeds cannot recover
that missing measurement.

## The baseline and the change

`latency_ms` measures the time through an operation, including the calls
it waits for. Use `local_work_ms` when the only known input is the time
the operation spends on its own work. An endpoint or database operation
takes exactly one. This distinction prevents double charging a caller
that spends most of its time waiting for a dependency.

The [application layer](../../src/api.rs) first compiles the candidate,
including its events. A separate compilation resolves the baseline
against its own resources. This allows a new deployment with three
replicas to test losing two of them even if the original had only one.
A single scenario doubles as the baseline with its events removed.
For several scenarios, choose an event-free `calibration.baseline`.
For deployment changes, supply the old deployment as `--baseline-scene`.
Otherwise the current scene at the lower end of each replica range
supplies the reference configuration.

```mermaid
sequenceDiagram
    participant A as Agent
    participant S as api::Study
    participant F as calibration::Study
    participant W as world::execute
    participant R as Recorder
    A->>S: Scene, scenarios, invariants, optional baseline scene
    S->>S: Compile and validate inputs
    alt Validation only
        S-->>A: Configuration checks without traffic
    else Measured routes
        S->>F: Prepare once for the study
        loop Each timing hypothesis
            F->>W: Profile baseline by dependency depth
            W-->>F: Wait, dependency completion and observed duration
            F->>F: Estimate schedules and retain bounded breakpoints
            F->>W: Rerun complete baseline
            W-->>F: Accept, refine or reject with evidence
        end
        alt No compatible fit
            F-->>A: Static findings and missing evidence
        else A fit reproduced the baseline
            loop Each deployment, scenario, fit and trial seed
                F->>W: Run baseline with frozen timing
                F->>W: Run candidate with the same timing and seed
                W-->>F: Both sets of findings
            end
            F-->>S: Selected schedule, seed and all trial comparisons
            S->>W: Execute selected witness
            opt Recording requested
                W->>R: Checkpoints, observations, fit and report
            end
            S-->>A: Selected report and evidence across trials
        end
    end
```

A measured route requires a baseline caller and a timeout. The smallest
configured incoming timeout among reachable callers bounds a shared
profile. Each measured ingress needs a client deadline. Split the route
into distinct operations if the measurements come from different caller
populations. A propagated deadline can further shorten an actual attempt.
The [curve compiler](curves.md) uses the bound for a missing upper knot.
A duration at that bound can describe a timed-out observation. It says
nothing about how long abandoned work would take to complete.

## What the scheduler observes

A client measurement begins when the attempt starts, before acquiring a
connection. A server measurement starts on arrival at the destination.
A handler measurement starts at worker admission. All three end when the
operation produces a result. The current protocols model outbound transit
only. A reply is delivered on the completion tick.

```mermaid
sequenceDiagram
    participant A as Caller
    participant P as Outbound pool
    participant B as Destination
    participant D as Required dependencies
    A->>P: Start client measurement
    P->>B: Acquire a slot and deliver the request
    Note over B: Start server measurement
    B->>B: Wait for a worker
    Note over B: Start handler measurement
    B->>B: Delay first dispatch by fitted lead
    par Own processing
        B->>B: Mark local work complete
    and Required calls
        B->>D: Issue unblocked calls
        D-->>B: Replies unlock dependent steps
        B->>D: Start newly eligible calls
        D-->>B: Last required reply
    end
    B-->>A: Return when both conditions hold
```

The scheduler records the time from the chosen origin to admission
(`W`) and the duration from initial dispatch to the last required
reply (`C`). A queue, a retry or the slowest concurrent branch can
therefore change `C`. A call with `after` waits for all named
prerequisites. The initial lead is charged once. No user-specified
offset is required.

## Fitting and rejection

[The fitter](../../src/calibration/fit.rs) starts the measured operations
with zero provisional overhead. It profiles the baseline from the leaves
up, rerunning the scheduler as each dependency level acquires its own
timing rules. It pairs sorted samples of `W + C` with sorted draws from
the measured parent distribution `P`. This is one feasible assignment
to test. A pair with `W + C > P` rejects that assignment. The calculation
never subtracts the p99s of two independent series.

For a matched pair the available slack is `P − W − C`. The lead is the
chosen fraction of that slack, rounded down to whole milliseconds.
At 100% lead, all local work precedes dispatch. At smaller leads, local
work extends through `P − W` while the dependency executes. These
are hypotheses about scheduling. They do not measure CPU consumption.
For a 100% lead, making the dependency faster can shorten the parent.
For smaller leads the parent can still be waiting on its own work.

The fitted model stores wait and dependency costs at breakpoints in
the draw range. When a new request starts it samples the measured
curve, looks up the fitted costs and obtains its local duration and
dispatch delay. The actual dependency still executes against live
pools, workers and timers. A multiplier on a service scales its local
duration and lead. Added processing delays dispatch by the same lead
fraction of the added time for a measured route.

A queue can itself generate a latency distribution. Consider two
simultaneous arrivals every 20 ms at one worker. If service takes 5 ms,
one request finishes after 5 ms and the other after 10 ms. Assigning
each request a random 5 or 10 ms of service introduces another wait.
When a server-side empirical profile of a leaf fails reconstruction
and the probe observes queueing, the fitter also tests constant work
at the shortest measured duration. This explanation must reproduce
the supplied histogram on replay. The [queue control](../../tests/calibration.rs)
checks the 7,500 request-milliseconds accumulated by 500 pairs.

The final pass runs the entire baseline. Checks include the distribution
of retained durations, each observed percentile, sample sufficiency
and censoring. A rank that reaches the timeout counts as censored only
when the admitted operation also expires at the expected measurement
boundary. Other failed attempts on measured routes invalidate the fit.
Raising a timeout beyond a truncated profile leaves recovery uncertain.
The [acceptance rule](../formal/specification.md#acceptance-and-reuse)
specifies the tolerances and the [pairing argument](../formal/proofs.md#what-does-a-feasible-calibration-establish)
explains what can be inferred.

## What varies between trials

The fitter holds a baseline seed fixed and evaluates candidate schedules
under alternative [curves](curves.md), relationships between latency draws
and fractions of the available slack. A single measured parent defaults
to 0%, 50% and 100% lead. Multiple measured parents also get trials
where one waits until the end of its available slack and the rest start
immediately. A [shared worker test](../../tests/calibration_histories.rs)
shows why this matters. Shifting both callers together leaves a gap.
Shifting only the first caller makes both requests compete for one worker.

For each accepted fit, a pair of runs shares the same trial seed.
Changing the seed tests sensitivity to random draws. Changing the
scenario, event or deployment tests the infrastructure. Changing the
fit tests ambiguity in the original observations. The [report](../reference/api.md#read-calibration-evidence)
distinguishes all three. The number of tested hypotheses is a search
count. It has no production probability attached to it.

## Limits and replay

Each probe retains up to 100,000 samples per measured route and at most
one million in total. The fitter retains at most 4,096 breakpoints per
route, two million across fits and 250,000 measured anchors across
hypotheses. It allows three feedback adjustments after the initial
bottom-up fit. The full baseline must pass after compression and any
adjustments. A rejected fit does not prove that the real system is
impossible. The sample, measurement boundary or tested execution
assumptions may be inadequate.

A study caps the product of schedules, correlations, curves and seeds
at 64 trials per scenario and deployment. Additional mixed schedules
that do not fit appear as `untested_models`. A clean partial search exits
with incomplete evidence. Tests cover a finite subset of possible
relationships. A shared regional slowdown, for example, could make
unrelated requests slow together across time.

A recording saves the selected fit with the inputs. Inspection rebuilds
the distributions from those inputs, restores the fitted schedules and
resumes the kernel at a checkpoint. It never needs the original files.
Direct replay recomputes the study. Use `--trial N` with `replay` to see
a different compatible execution. See [the CLI](../manual/cli.md) and
[the recording design](recording.md).
