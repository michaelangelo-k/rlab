# How rlab runs a simulation

rlab checks whether a deployment can violate a reliability constraint.
The first check uses the configuration alone. The second runs a particular
workload against replicas with finite resources. A database with 400
session slots and clients configured to open 422 already has a capacity
conflict. Whether any request actually fails depends on how long those
clients hold sessions and when they need them.

This distinction determines what the program must keep in memory. The
configuration check needs the number of replicas and the pool sizes.
The simulation also needs to know which replica owns each open connection,
which request is using it and when the next waiter can acquire it.

## From three documents to an executable model

The [CLI](../../src/cli.rs) and [standard input API](../../src/rpc.rs)
both call the [application layer](../../src/api.rs). An agent supplies
the infrastructure in a scene, the workload and call graph in a scenario,
and service objectives in an invariants document. The application resolves
replica ranges into a concrete deployment before constructing the model.
A sweep repeats that process for the selected deployments.

```mermaid
flowchart TD
    CLI["rlab run"] --> API["api::Study"]
    RPC["rlab api --stdio"] --> API
    API --> Compile["Parse scene and scenarios, bind rules"]
    Compile -->|Invalid declaration| Error["Return input error"]
    Compile -->|Valid model| Mode{"Validation only?"}
    Mode -->|Yes| Static["Check configured capacity and time budgets"]
    Static --> Configuration["Return configuration findings"]
    Mode -->|No| Timing{"Measured response times?"}
    Timing -->|Yes| Fit["Calibrate on the baseline"]
    Fit -->|No compatible fit| Insufficient["Report static findings and missing evidence"]
    Fit -->|Compatible fits| Pairs["Run paired trials and select one for inspection"]
    Pairs --> Kernel["world::execute"]
    Timing -->|Explicit local work| Plan{"Can the requested result use the exact fanout summary?"}
    Plan -->|Yes| Fanout["fanout::Plan::run"]
    Plan -->|No| Kernel
    Kernel -->|Recording enabled| Writer["Observer and SQLite writer"]
    Fanout --> Report["Report configuration and runtime findings"]
    Kernel --> Report
    Writer --> Record["Recording for inspection"]
```

[Input compilation](explicit-inputs.md) resolves each qualified route
name, client and prerequisite into indices. For example, a call from
`api.get` to `data.read` needs the route index for `data.read` and the
index of the client that connects each API replica to `data`. An unknown
operation or mismatched protocol prevents execution. A valid configuration
with an unsafe budget remains executable so the simulation can test it.

### What the static checks establish

[The invariant module](../../src/invariant.rs) combines the embedded
[rules](../../base_invariants.yaml) with the supplied objectives.
It counts each configured client pool once per source replica, even
if the workload never uses that pool. It also walks the reachable call
graph to compare a caller's deadline with the time downstream attempts
and backoffs could consume. Sequential prerequisites add to that budget.
Independent calls can overlap.

If A waits five seconds for B and B allows two three-second attempts
to reach C, the reservation exceeds A's deadline by one second.
Forwarding the deadline restricts the second attempt to the time left.
It cannot guarantee that C will respond within that time. The
[static finding](../manual/invariants.md#what-can-fail-before-the-first-request)
has no event timestamp. It applies even when every first attempt succeeds.

### How response times become work

`latency_ms` describes the observed duration at a specified measurement
boundary. A service that responds in 100 ms might already have waited
90 ms for a dependency. Adding the entire 100 ms to that wait would
count the dependency twice. [Calibration](calibration.md) tests how much
work can occur locally and how much can overlap the call, using the
configured baseline. The [latency curves](curves.md) define how measured
percentiles become samples. A route with known `local_work_ms` supplies
its own processing time directly.

The dependency graph constrains every successful response. Two required
calls lasting 20 and 30 ms need at least 30 ms if both can start together.
If the second depends on the first, the lower bound is 50 ms. These
calculations hold for a particular request. Adding the two p99 values
does not give the p99 of their sum, since the slowest calls can occur
on different requests.

### How calibration selects an execution

[The calibration study](../../src/calibration/study.rs) tests each
candidate timing assumption by running the [baseline](../../src/calibration/fit.rs)
with the general scheduler. A compatible model must reproduce the
measured response times at the declared boundary. For each compatible
model and seed, rlab runs both the baseline and the proposed deployment
with that same fit. A fault on the proposed deployment can then make
a caller late. Refitting against the slower run could absorb the
regression into a different estimate of local work.

The [evidence](../reference/api.md#read-calibration-evidence) records
the assumptions, rejected fits, individual trials and new or resolved
violations. The program selects one trial for the main report, time
series and replay. A route that failed on 1,000 requests in that trial
may have failed on none under another compatible fit. Read the
classification alongside the selected counts.

## What the simulator constructs

The general executor in [world.rs](../../src/world.rs) gives each actor
replica independent state. `World` holds references to the compiled
model, one scenario and its rules. Its mutable `Kernel` holds everything
that must survive from one millisecond to the next.

| State owner | State that must survive | Why it matters |
| --- | --- | --- |
| Replica | Worker count in use, waiting tickets, sessions accepted, outbound pools | Two replicas of the same service can have different queue depths. |
| Outbound pool on one replica | Leased and idle sessions, their destinations, acquire queue, resolver and balancing cursor | Returning a connection can free a client permit while retaining a server session. |
| Request arena | Live operations, parent links, pending replies, worker and lease ownership, deadlines | The caller can stop waiting before the receiver releases resources. |
| Scheduler | Current tick, future timers and actions, immediate work queue | A deadline can expire in the same millisecond that work finishes. |
| Workload stream | Sampled rate, fractional carry, request ordinal | A retry must leave future external traffic unchanged. |
| Statistics and rules | Per-route counts, histograms, objective windows, threshold durations and findings | Inspection midway through a run needs evidence accumulated before that tick. |

The actor model describes who owns state. One deterministic scheduler
executes all transitions. A worker represents a unit of modeled concurrency,
so simulating thousands of workers requires no corresponding host threads.

## What happens during one millisecond

`world::execute` starts at tick zero. Each step uses the virtual clock
even if processing that step takes longer than one millisecond of wall time.
Scheduled effects cover a half-open interval. A slowdown ending at tick
400 no longer applies to work admitted at 400.

```mermaid
sequenceDiagram
    participant E as world::execute
    participant K as World::tick
    participant C as calls.rs
    participant P as pools.rs and routing.rs
    participant O as Observer
    loop Each millisecond, including drain
        E->>E: Check budget and optionally checkpoint before tick t
        E->>K: Advance tick t
        K->>K: End old effects, then start new effects
        K->>C: Expire deadlines and acquisition waits, deliver cancellation
        C->>P: Release resources of terminated work
        K->>P: Retire expired idle sessions and restore minimums
        K->>K: Settle due deliveries, launches, completions and wakes
        K->>P: Grant capacity to existing waiters
        K->>K: Settle resulting work
        K->>K: Inject workload in stream order and settle it
        K->>K: Check sustained pressure and count active operations
        K-->>E: Frame complete
        opt Recording
            E->>O: Close the sample for tick t
        end
    end
```

A frame separates expiries from ready work. Expiry runs first, so a
reply due exactly at the deadline is late. `settle` removes the next
immediate action from the front of a queue. New work due in that same
tick goes to the back. A zero-duration call can complete without
advancing the clock. Positive work schedules a future completion, and
its worker remains occupied in the meantime.

Each active workload stream adds its current rate to an integer counter
measured in thousandths of a request. The scheduler injects the quotient
on division by 1,000 and carries the remainder into the next tick.
At 2,500 requests per second, successive frames receive two, three,
two, three requests. A sampled rate changes at a window boundary. Within
that window the stream spreads work evenly. The scenario can superimpose
shorter streams but cannot infer sub-window bursts from an average rate.

## How a request reaches a worker

Ingress uses round robin over available service replicas. Each receiving
replica admits a request if it has a free worker. Otherwise it queues the
request if there is space or rejects it. A worker remains occupied while
the handler waits for downstream replies.

A downstream attempt adds a second admission decision at the caller.
The caller starts its timeout **before** asking its outbound pool for a
connection. Waiting for the connection therefore reduces the time the
receiver has to reply.

```mermaid
sequenceDiagram
    participant H as Parent handler
    participant P as Client pool
    participant R as Resolver and balancer
    participant D as Destination replica
    H->>P: Start attempt timer and request a permit
    alt All permits leased
        P->>P: Queue until grant or expiry, or reject if full
    else Permit available
        P->>P: Lease a permit
    end
    opt Permit granted
        alt Idle session available
            P->>P: Reuse the pinned destination
        else New session required
            P->>R: Pick an endpoint from the current DNS answer
            R-->>P: Replica index or unavailable
            P->>D: Check availability and session capacity
            D-->>P: Open or refuse
        end
        opt Session acquired
            P->>D: Deliver after outbound network delay
            D->>D: Admit, queue or reject the attempt
            D-->>H: Return the outcome when available
            P->>P: Return reusable session or close it on release
        end
    end
```

[Routing](../../src/world/routing.rs) chooses an endpoint only when a
session opens. Round robin, seeded random selection and least-loaded
selection act on that pool's resolver state. A reused session remains
pinned even when the resolver has refreshed. These [protocol models](../reference/protocols.md)
allow one in-flight operation per session. PostgreSQL also imposes a
destination connection limit. Open sessions include idle ones, while
a database worker is occupied only when executing a query.

## When a handler can reply

On admission [calls.rs](../../src/world/calls.rs) decides which conditional
calls to send and reserves one answer slot per selected copy. It also
reserves slots for calls blocked by prerequisites. A handler can succeed
only after its local work has finished and every selected slot has a
successful answer. An early local completion leaves the handler waiting.

For a concrete ordering, [the chain fixture](../../tests/fixtures/chain)
requires `payments.authorize` to wait for `pricing.quote`. At tick 400 a
checkout starts with a 100 ms deadline. Pricing takes 60 ms under the
configured slowdown. Authorization also needs 60 ms.

| Tick | Transition | State after the tick |
| --- | --- | --- |
| 400 | Admission reserves two answers and launches pricing. | Checkout holds a worker and a pricing connection. No payment timer is running. |
| 402 | Local work finishes. | Checkout still needs both answers. |
| 460 | Pricing succeeds. The final prerequisite clears and authorization starts. | Its own 80 ms timer begins. Checkout has 40 ms remaining. |
| 500 | Checkout's deadline expires. | Checkout fails and cancels authorization. |
| 520 | The original authorization completion comes due. | Its operation has retired. The scheduler ignores the stale completion. |

A retry uses the same answer slot as the failed attempt. Each attempt
has a new timer and can reach a different replica. The policy determines
how long to wait between attempts. A final failure ends the parent and
cancels the outstanding siblings. No dependent call can launch from a
failed prerequisite.

The request arena reuses storage. Each scheduled operation carries a
slot and a unique serial number. When a timer fires, the scheduler
compares both values with the current occupant. A completion left over
from the first attempt cannot release the worker of a later retry.

### When a receiver outlives its caller

A timeout determines the outcome for the caller. A separate transition
determines when the receiver relinquishes its resources. A queued or
running operation can continue until cancellation arrives or it finishes.
A forwarded receiver deadline can end it earlier. An operation still
waiting at the caller or in transit can be removed immediately.

```mermaid
sequenceDiagram
    participant A as Caller
    participant P as Pool
    participant B as Receiver
    A->>P: Launch attempt 1
    P->>B: Admit on worker 1
    A->>A: Timeout while worker 1 is still busy
    A->>P: Retry after policy delay
    alt Spare permit
        P->>B: Attempt 2 can overlap attempt 1
    else No spare permit
        P-->>A: Queue or reject retry
    end
    B->>B: Cancellation arrives or attempt 1 finishes
    B-->>P: Release worker and discard abandoned session
```

This sequence assumes delayed cancellation, no earlier receiver deadline
and a retry that becomes eligible during the delay. The original lease
remains occupied until physical release. The caller receives exactly one
outcome for that attempt. A later successful finish cannot reverse it.

## What makes a comparison reproducible

Each external request gets a deterministic sampling key from the scenario
seed, workload stream index and request ordinal. Each downstream attempt
extends that key with the call step, copy and attempt number. Changing
one retry policy therefore leaves the draws of unrelated requests
intact. Reordering streams or calls can change those keys. Load balancing
also depends on session opens, so a deployment change can alter the
destination while preserving the original work draw. See the [key
definitions](../formal/specification.md#deterministic-draws).

The [fanout executor](execution-fidelity.md) discards individual identities
only for summaries where future actions cannot alter the sampled outcome.
Recording and replay use the general executor. Changing the execution
strategy must preserve the complete report for a fixed model and seed.

## When the engine evaluates an invariant

Some violations can last less than one tick. For instance, an attempt
can acquire the last permit and immediately fail to open a session.
The pool check runs at acquisition and catches that transition even if
the permit is free again by the end of the tick. A chart of end-of-tick
occupancy can miss it.

The [built-in rules](../manual/invariants.md#built-in-layer) use
three different kinds of evidence.

| Evidence | Decision point | Example |
| --- | --- | --- |
| Configuration | Before issuing requests | Configured client capacity exceeds a destination limit. |
| Transition | When a specific action occurs | A timer expires or an open connection takes a database to 95% of its limit. |
| Sustained state | After all work in a frame settles | Worker occupancy reaches capacity for 1,000 consecutive ticks. Dropping below capacity resets the counter. |

User objectives group attempts by their start time. A p99 objective
covers successful attempts only. Timeouts still count toward the
corresponding failure and success-rate checks. When fewer than
`min_samples` eligible attempts are available, the objective lacks
evidence. The [invariants manual](../manual/invariants.md#user-layer)
explains how to distinguish that result from a passing window.

## How the run ends

At the end of the workload the scheduler stops injecting requests and
continues until every operation has ended. Idle sessions may remain open.
The kernel reconciles server session counts with the sessions retained by
clients. It also requires every external request to have returned, every
queue to be empty and every worker and answer slot to be released.

Two independent counters check operation lifetimes. One sums the number
of live operations at the end of each tick. The other sums
`end_ms - start_ms` on release. Both count the milliseconds each
operation spent in the system. A mismatch aborts the run.

The [report](../../src/world/report.rs) closes user objective windows,
groups violations and reports missing samples separately. Windows use
the start time of the operation. Chart buckets count outcomes when
they become visible. A late reply can therefore change a check assigned
to an earlier window. The [metrics reference](../reference/metrics.md)
defines the population and units for each series.

## Reading results from another process

An agent can use `--json` or `--yaml` and inspect the exit code after
each command. An interactive frontend can keep `rlab api --stdio`
running and send [RPC requests](../reference/rpc.md). In either case
the binary owns the interpretation of a route, a metric and a timestamp.

With recording enabled, the [observer](../../src/observation.rs) collects
counts, gauges and histograms. The [writer](../../src/recording.rs)
stores them in SQLite alongside inputs, events, reports and optional
checkpoints. The [query layer](../../src/query.rs) can combine complete
buckets or reconstruct an interval from a checkpoint. The frontend asks
for a graph, a time series or a frame and chooses how to render it.
It never needs to know the layout of the database.

## Inspecting a frame

Run these commands from [the chain fixture](../../tests/fixtures/chain)
with the release binary on your path. The simulation deliberately
returns exit code 1.

```sh
work=$(mktemp -d)
rlab run scene.yaml scenarios.yaml invariants.yaml --record "$work/chain.rlab" || test "$?" -eq 1
rlab replay scene.yaml scenarios.yaml invariants.yaml --scenario promotion --at 500ms --json > "$work/direct.json"
rlab inspect "$work/chain.rlab" --at 500ms --json > "$work/resumed.json"
cmp "$work/direct.json" "$work/resumed.json"
```

Both outputs describe the state **after** tick 500. Direct replay starts
at zero. Inspection restores a checkpoint from just before tick `c` and
executes ticks `c` through 500 inclusive. The [recording design](recording.md)
explains how the binary finds the checkpoint without storing every frame.

The snapshot's `actors` map describes replicas and pools. In
`snapshot.requests`, use `root` and `parent` to trace live operations.
`blocked_calls` counts calls waiting on prerequisites. `deadline_ms` and
`receiver_deadline_ms` identify the timers each side knows about.
`caller_done_ms` and `cancel_at_ms` distinguish an abandoned request
from work that has stopped. `snapshot.changes` samples up to twelve
failed terminations in that tick. Use the report for totals.

## Resource limits

Inputs are limited to 4 MiB per file. A scenario has a 24-hour duration
limit and a further 24 hours for draining. The engine aborts with exit 2
if it exhausts its budgets for live operations (10 million, exclusive), total starts
(10 billion, exclusive), scheduled and immediate actions (2 million), populated
objective windows (500,000), or frame scans (100 billion weighted units
based on replica, pool, stream and event counts). A separate limit of
2 million covers reserved answer slots plus dependency records. At most
2 million sessions can be open at once. Each open attempt costs one unit
of a 100 million unit budget, or the number of candidate replicas for
least-loaded routing if larger. Deadline analysis allows 2 million
propagation and comparison steps per scenario. The CLI accepts at most
50,000 violation keys across the selected scenarios. These execution
guards limit local resource use. Reduce scope or length before retrying.

If pending actions would exceed the limit, the scheduler first drops
stale generations, preserving the order of every surviving action.
These scans can inspect up to 40 billion records in total, [four times
the start limit](../formal/proofs.md#reclaiming-a-stale-timer). Other
limits can stop a run well before it reaches 10 million live operations.
No partial recording is published.

## What the architecture can establish

The [formal specification](../formal/specification.md) defines the
transitions a conforming implementation should make. The [proofs](../formal/proofs.md)
derive properties of those definitions. The [coverage table](../formal/coverage.md)
connects each implemented capability to tests and independent
predictions. These checks cover a finite set of Rust executions. They
leave open two questions when interpreting a finding.

**Does the mechanism require a model assumption?** An HTTP/1 connection
in rlab carries one operation at a time. A failure caused by that
restriction does not transfer directly to a multiplexed protocol.
Similarly, varying replica counts runs separate deployments. It omits
the period when a real controller adds or removes replicas. Consult
the [protocol reference](../reference/protocols.md) and
[model limitations](../engineering/TECHDEBT.md) before applying a result.

**Does the proposed change cause the difference?** Hold the workload,
objectives and baseline measurements fixed. Reproduce the failure,
then rerun the previous deployment under the same conditions. If both
deployments fail, the execution exposes a vulnerability but provides
no evidence that the change introduced it. If only one timing assumption
makes the change fail, report the assumption and the measurement that
would resolve it.

The general scheduler retains ownership long enough to answer those
questions, at a cost that grows with active operations, queued timers
and the state saved at checkpoints. The specialized summary path gives
up request-level inspection so it can process much larger independent
fanouts. The [benchmarks](../performance/README.md) measure those
workloads separately.
