# How RLab runs a simulation

Consider one worker with no queue. Two requests arrive at 0 and 400 μs.
Increasing the response time from 300 to 600 μs causes the worker to
reject the second request. With 800 μs between arrivals both succeed.
Both starts fall within the first millisecond in either case. Their
order alone cannot tell us whether the worker is free. RLab compares
the two deployments at the same arrival times. Steady, Random and
Bursty traffic patterns test how much the result depends on spacing.

The test [two_arrivals_in_one_millisecond_can_be_distinguished](../../src/world/execution_tests.rs)
also checks the boundary. Completion at exactly 400 μs frees the worker
before the next admission. A completion one picosecond later leaves it busy.

## From three documents to an executable model

The [CLI](../../src/cli.rs) and [standard input API](../../src/rpc.rs)
call the same [application layer](../../src/api.rs). A scene describes
actors and their capabilities. A scenario supplies traffic, calls and
disturbances. Invariants specify objectives in addition to the built-in
configuration and runtime checks.

```mermaid
flowchart TD
    Files["Scene • scenarios • invariants"] --> Compile["Compile and validate"]
    Compile --> Config["Configuration findings"]
    Compile --> Fit["Infer timing from original response percentiles"]
    Fit -->|Compatible schedules| Freeze["Freeze one schedule per pair"]
    Fit -->|None| Gap["Report missing evidence"]
    Compile --> Pattern["Generate one traffic pattern"]
    Pattern --> Before["Simulate original"]
    Pattern --> After["Simulate change"]
    Freeze --> Before
    Freeze --> After
    Before --> Compare["Match requests and objective windows"]
    After --> Compare
    Compare --> Report["Report regressions, recoveries and coverage"]
    Report --> Inspect["Replay or record a selected run"]
```

[Compilation](explicit-inputs.md) binds names and aliases to stable actor,
route, call and stream identities. It resolves every call to one destination
and a client of the matching protocol. The execution loop uses dense indices
for access. A logical draw depends on the stable identity, never the offset
of a declaration in a file. Renaming a service or inserting an unused actor
leaves existing draws intact. [Deterministic draws](../formal/specification.md#deterministic-draws)
specifies the addresses.

[Configuration checks](../manual/invariants.md) can establish a conflict
before starting any requests. Twelve clients configured for 50 database
connections each can collectively exceed a 400-session limit. Actual
refusals depend on how many sessions those clients hold and where they
open them. A warm pool can consume capacity without traffic.

[Calibration](calibration.md) starts from inclusive receiver response
percentiles. A 100 ms response that already waits 80 ms for another
service must not automatically cost 180 ms. Several schedules may fit.
For each one, freeze the inference before comparing the deployments.
The study keeps separate results for different schedules and traffic
patterns. The main report, recording and replay describe the selected run.

## Who owns what

The [general executor](../../src/world.rs) operates a single virtual clock.
Modeled workers provide concurrency. A worker need not occupy a host thread.

| Owner | State and decisions |
| --- | --- |
| Actor replica | Shared workers and admission queue across its receiving capabilities. PostgreSQL admission also checks that replica's session count. |
| Client on a replica | One pool per target and protocol. It tracks permits, waiters, pinned idle sessions, outstanding requests by endpoint, DNS answers and selection cursor. |
| Operation | Its caller, launch time, timeout, receiver state, acquired resources, pending dependency replies and attempt number. |
| Scheduler | Current time, timed actions, expiry timers, disturbances, pressure alarms, pool maintenance and a queue for reactions at the same time. |
| Traffic generator | One lazy cursor per stream with its remaining intensity, rate window and ordinal. |
| Evidence | Outcomes, service objectives and duration integrals. A separate observer can write charts and request events. |

A client choosing an endpoint cannot inspect a server's worker queue.
Its [selection function](../../src/world/routing.rs) receives the eligible
address range and reads its own pool. A server can refuse the subsequent
open. This distinction matters with stale DNS, simultaneous calls and
connection limits. [Protocol semantics](../reference/protocols.md) covers
session reuse, failure and cancellation for both clients.

## Advancing time

A timestamp is a relative unsigned 64-bit count of picoseconds. There
are one billion picoseconds in a millisecond. RLab jumps straight to
the next event. A one-day scenario with a single 1 ms operation at the
start and no recording visits three instants including the final horizon.
No work runs for each empty picosecond or millisecond.

```mermaid
sequenceDiagram
    participant E as world::run
    participant K as World::advance
    participant C as calls.rs
    participant P as routing.rs and pools.rs
    participant O as Observer
    loop At each reached instant
        E->>O: Optional checkpoint before this instant
        E->>K: Settle due events
        K->>K: Fire sustained alarms and install capacity changes
        K->>C: Expire waits and deliver cancellations
        K->>C: Process completions
        C->>P: Release workers and leases
        K->>P: Retire idle sessions, refill, grant waiting work
        K->>K: Settle reactions and timed launches or deliveries
        K->>K: Admit generated arrivals and settle each
        K->>O: Record changed resources
        E->>E: Integrate occupancy and jump to next instant
    end
```

Disturbances occupy half-open intervals. At a shared boundary only the
new effective worker count is installed. Lowering a limit leaves active
workers in place. A later increase grants waiting requests without waiting
for another arrival.

Timeout wins against a reply or grant at the same time. A completion
precedes a new arrival. Actions caused by a transition join the back of
the immediate queue. A zero-duration request can complete at its start
time. These are explicit modeling decisions. The distinction between
elapsed time and instantaneous reactions is developed in
[Liu, Matsikoudis and Lee](https://ptolemy.berkeley.edu/publications/papers/06/timedconcurrentsystems/).
[Peschlow and Martini](https://eudl.eu/doi/10.4108/nstools.2007.2019)
examine how simultaneous events can change simulation results.

The [traffic generator](../../src/traffic.rs) schedules arrivals independently
of responses. Generated timestamps colliding at one receiving actor take
the next free picosecond in deterministic order. This applies only to
external arrivals. A timer at the exact completion time stays there.
A cursor holds either its next arrival or the time to resume looking for
one. It samples a rate once per window and keeps the remaining intensity
when yielding after 64 windows. The scheduler resolves all cursors due at
the same time before deciding which arrival wins a tie. A visit with no
arrival consumes no request ordinal. Checkpoints include the pending
searches and sampled rates. Both executors check cancellation during long
stretches of sparse traffic.

See [why RLab uses three traffic patterns](paired-execution.md#traffic-patterns)
and [how the generator computes each start](../formal/specification.md#generating-traffic-patterns).

The calendar groups actions sharing a timestamp in a `BTreeMap`. The
engine retains the order of expiries and settles due completions before
launches and deliveries. Separate ordered sets schedule pool maintenance
and pressure alarms. Only changed resources need their alarms reconsidered.
The common path scales with scheduled activity and contention.

### Why group simultaneous actions?

When eight children finish at the same time, the executor retrieves a
single frame containing all eight completions. A heap with one entry per
action needs eight removals. The [calendar measurements](../performance/execution-probes.md#simultaneous-actions)
show how much the difference depends on the number of simultaneous calls.

## Following one call

A worker remains occupied while the handler waits for required replies.
Each selected call copy has an answer slot. Its attempt starts when all
prerequisites have succeeded and the fitted dispatch delay has elapsed.
A retry creates a new operation with its own timer. It retains the same
answer slot. See [the launch and join implementation](../../src/world/calls.rs).

```mermaid
sequenceDiagram
    participant H as Parent handler
    participant P as Client pool
    participant D as Receiver
    H->>P: Start timeout and request a permit
    P->>P: Wait if full or reject if queue full
    P->>P: Select or reuse a pinned connection
    P->>P: Increment outstanding for this endpoint
    P->>D: Deliver after transit
    D->>D: Admit, queue or reject
    alt Reply before expiry
        D-->>P: Result
        P->>P: Decrement outstanding and release lease
        P-->>H: Answer or retryable failure
    else Timeout
        P->>P: Decrement outstanding
        P-->>H: Timeout, possible retry
        P->>P: Close abandoned HTTP connection or drain PostgreSQL
        D->>D: Finish or cancel independently
    end
```

The arena gives a newly allocated operation a fresh serial even when it
reuses a slot. A late reply or cancellation must still find its original
operation. A detached receiver can continue consuming a worker and issuing
calls. Once it finishes, its late result only releases resources. The
caller has already received its outcome.

In [abandoned_http_frees_the_lease_while_postgres_drains](../../src/world/execution_tests.rs),
the first attempt times out at 5 ms while the receiver still holds a
worker. The client pool has one permit. Closing the HTTP connection
frees that permit for the retry. A PostgreSQL session draining a late
result keeps the permit until 10 ms, so an immediate retry fails with
`pool_full`.

To isolate the effect of [session release](../reference/protocols.md#when-a-caller-stops-waiting),
set `retry.initial_delay_ms` to 5 on the PostgreSQL connection. In the
first Steady run, the retry starts at 10 ms and succeeds. A delay of
4.999999999 ms starts it one picosecond too early. The original attempt
violates its deadline in both runs.

## Accounting and observations

On a jump from `t` to `u`, add `live × (u − t)` to occupancy. Independently
add `retired − started` to total operation time on retirement. These
unsigned 128-bit sums must agree after drain. Workers, waiters, pending
answers, leased connections and outstanding counts must all clear.
Remaining connections must be owned by idle pools, including an exact
reconciliation of PostgreSQL session counts per server.

A pressure check starts one timer at the beginning of each continuously
qualifying interval. Falling below the threshold cancels it. Reaching
the full interval counts even if a release happens at the same instant.
Observation buckets integrate a gauge's previous value up to the change
or bucket boundary. Instantaneous admissions, queue entries and changes
in session ownership also update transition peaks. For example, ten
nonoverlapping zero-duration requests on one worker give a transition peak
of one live operation and one busy worker. Both duration-weighted means
and both settled maxima are zero. [Recording](recording.md) explains the
storage and query boundaries.

The specialized [fanout executor](../../src/world/fanout.rs) checks
eligibility and runtime headroom before using a summary. If any assumption
fails it discards the partial summary and restarts the general executor.
Recordings and interactive replay always run the general transitions.
See the [equivalence argument](../formal/proofs.md#exact-fanout-summaries).

## Inspecting a frame

A checkpoint stores the state immediately before its timestamp. Replay
runs through the requested instant, even if it falls in an otherwise
empty interval. A snapshot identifies each operation and root, their
logical addresses, the parent, destination replica, attempt, elapsed
time and state. `blocked_calls` counts calls waiting on prerequisites.
`expires_at_ms` belongs to the caller. `receiver_expires_at_ms` is the
expiry visible to the receiver. `caller_done_ms` marks abandonment and
`cancel_at_ms` marks scheduled cancellation. Pool snapshots distinguish
outstanding requests by replica, leases, idle sessions and waiting calls.

For one failed request, inspection starts at a checkpoint preceding that
root's launch and continues through release of its last descendant. Changing
checkpoint frequency affects the work needed for inspection. It cannot
change a request's lifetime, its result or the events the trace includes.

## Resource limits

The general executor allows fewer than 10 million live operations and
fewer than 10 billion starts. Separate two-million limits apply to pending
actions, reserved answer and dependency slots, and open sessions. Reclamation
drops only stale generations before enforcing the pending limit. It charges
each record inspected against a 40-billion scan limit. The enclosing work
budget counts up to 100 billion visits, including scheduled actions,
changed resources, alarms, selection work, traffic-rate samples and calendar
scans. A fixed stream costs one sample. A variable stream costs one per
visited window, including windows with no requests. The compiler caps the
sum of variable windows at ten million per scenario. The optional worker
bound runs only if the traffic needs at most one million rate samples.
Limits apply even when no observer is attached.

The fanout summary charges one visit per operation plus its rate samples.
If it falls back, the study also pays for the discarded summary work.
The study reserves a general replay before selecting any result, even if
the user never records it. A successful summary reserves its rate samples
plus nine visits per operation. These cover two replica updates, two pool updates, two
routing visits, one work timer and two visits for expiry or reclamation.
The headroom check bounds simultaneous operations below one eighth of
the pending-action limit. A live operation needs at most one work timer,
one expiry and one immediate action. Consequently, when the pending
limit triggers reclamation, more than half of the inspected records are
stale. Two visits per stale expiry cover the whole pass. An expiry
removed by reclamation never fires. The summary admits no queues,
maintenance, retries or saturation alarms.

There can be at most 500,000 populated objective windows and 50,000
violation keys across the selected scenarios. Exact comparisons retain
up to two million failed root addresses per run. Above this bound, individual
failure matching reports missing evidence. The study also budgets its
calibration and simulation work. Incomplete coverage cannot establish a pass.
A failed recording is never published.
