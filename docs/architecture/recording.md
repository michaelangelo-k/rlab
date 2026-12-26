# From a simulation tick to a chart or frame

A chart can tell us that a database was full for 986 ms during one
second. It cannot tell us who held its sessions when checkout failed.
The latter question needs a frame of the simulation. rlab supports both
questions from one local file.

## How a run reaches disk

Without `--record` the [application layer](../../src/api.rs) parses the
inputs, runs the [kernel](../../src/world.rs) and returns the report.
A direct `replay --at` follows that same path from zero and stops after
the selected tick. This is the reference path for checkpoint tests.

For a calibrated model the [application](../../src/api.rs) records only
the selected trial. The input block includes the chosen fit and
assumptions. The [reader](../../src/recording.rs) restores the saved
timing rules and seed. Inspection therefore reproduces the selected
execution without repeating the search. Read `rlab report` to see the
[other trials](../reference/api.md#read-calibration-evidence).

Recording adds two consumers. The [observer](../../src/observation.rs)
counts starts and outcomes when they happen, and samples gauges once
each tick settles. The [writer](../../src/recording.rs) stores a completed
bucket whenever the next tick would fall outside it. With checkpoints
enabled, the writer also serializes the mutable kernel before the next
tick runs. An observer cannot grant a worker, change a timer or advance
a random stream.

```mermaid
sequenceDiagram
    participant U as CLI or stdio
    participant A as api::Study
    participant K as world::execute
    participant O as Observer
    participant W as recording::Writer
    participant D as Local SQLite file
    U->>A: Run a concrete scene, workload and rules
    A->>W: Create exclusive temporary file
    W->>D: Begin transaction, save original and resolved inputs
    A->>K: Start fresh kernel with observer
    loop Milliseconds through drain
        K->>A: Before tick t, check for cancellation
        A->>W: Flush completed buckets and event chunks
        opt Tick t is a checkpoint
            W->>D: Save state before t
        end
        K->>K: Apply changes, settle deliveries, inject load
        K->>O: Count transitions and sample settled resources
    end
    K->>K: Check conservation and close objective windows
    alt Simulation or recording error
        W->>D: Roll back and remove temporary file
        A-->>U: Execution error
    else Complete run, including failed checks
        K-->>A: Final report
        A->>W: Flush, store late decisions, report and metadata
        W->>D: Commit and close
        W-->>A: Link completed file at requested path
        A-->>U: Return report and verdict
    end
```

An objective can cover operations that started in a bucket written earlier.
Its decision becomes available only when all eligible outcomes are known.
At report time rlab records those decision counts by timestamp. A series
query combines them with the runtime occurrences in the corresponding
interval. The recording never needs to rewrite earlier buckets.

## Two ways to answer a query

An application can start a local process, open a recording once, and
request only the information visible on screen. For example, the client
can request a service graph and one-second connection counts, then ask
for a single frame when the user selects a point. Every arrow below
represents an actual call or a returned value. The renderer is external.

```mermaid
sequenceDiagram
    participant F as Frontend or agent
    participant S as rpc::serve
    participant A as api::Session
    participant Q as query::series
    participant R as recording::Reader
    participant K as world::execute
    F->>S: recording.open with path
    S->>A: Open recording
    A->>R: Check engine and input fingerprint, compile model
    R-->>A: Read-only handle
    A-->>F: Metadata and available interval
    F->>S: metrics.query with labels and time bounds
    S->>A: Execute named method
    A->>Q: Select interval and resolution
    alt Query is a union of whole stored buckets
        Q->>R: Read indexed buckets in time order
        R-->>Q: Counts, gauges and histograms
        Q->>Q: Merge, then calculate rates and quantiles
    else Query cuts through a bucket
        Q->>R: Read checkpoint at or before start
        alt Checkpoint available
            Q->>K: Resume and observe only requested interval
            K-->>Q: Newly formed buckets
        else Metrics only or corrupt block
            Q-->>A: Error with reason
        end
    end
    A-->>F: Series data or structured error
    F->>S: simulation.inspect at 2673 ms
    S->>A: Execute frame query
    A->>R: Read checkpoint at 2000 ms
    R-->>A: Kernel before tick 2000
    A->>K: Execute ticks 2000 through 2673
    K-->>A: Report with snapshot
    A-->>F: Same frame as replay from zero
```

The [query layer](../../src/query.rs) never estimates an intermediate
state from the two nearest measurements. It can merge adjacent stored
buckets with exact integer arithmetic for counts and histogram ranks.
If a requested boundary splits a stored bucket, it reconstructs the
requested interval using the same execution loop. It discards observations
from before the requested start. Rates and means use floating-point division
only at presentation.

## What makes a checkpoint sufficient?

Take a call still waiting for a worker at 2,000 ms. Its deadline, queue
ticket, held lease, parent and scheduled timers all affect what happens
next. The number of waiting calls alone cannot determine who expires
first. The serializable `Kernel` therefore owns the complete mutable
state, including the identity counters that distinguish a stale timer
from a new occupant of the same request slot.

A checkpoint labeled `c` stores the state immediately **before** tick
`c`. To inspect tick `t` with checkpoint period `P`, read the block
at `c = floor(t / P) × P`. Process `t − c + 1` ticks. For 2,673 ms
and a 1,000 ms period the answer is 674 ticks. Even a seek to exactly
2,000 ms must run one tick to reconstruct the changes that occurred
during that millisecond. A complete run also stores checkpoints during
drain when work survives the end of traffic.

The immutable model and rules are compiled from the saved inputs.
The observer, output buffers, diagnostic counters and display settings
do not influence the simulation. The [induction argument](../formal/proofs.md)
assumes a lossless checkpoint and the same transition semantics. The
[executable tests](../../tests/recordings.rs) test those assumptions at
the CLI boundary. They launch a separate process for each path, compare
whole output byte strings and check the actual starting tick and transition
count from `--trace`. A damaged selected checkpoint must fail inspection.
A silent restart from zero would violate that test even if its answer
looked identical.

## Following a request across checkpoints

A failure at 500 ms can belong to a checkout that started at 400 ms.
Resuming at 500 ms would omit the earlier pricing call. For
[`request.inspect`](../reference/api.md#follow-a-failure), the
[query](../../src/query.rs) checks the selected failure against the
stored row, then steps back from the checkpoint at or before the failure.
It stops at the first checkpoint whose last allocated operation serial
is smaller than the root ID. This is the latest checkpoint before launch.

The engine replays all competing work. The [observer](../../src/observation.rs)
collects events only for the selected root. At each launch it copies the
parent's operation serial and the attempt number. It counts an operation
as live until the arena releases it, including any work that continues
after a caller timeout. Inspection can end at the first complete tick
with no live operations for that root after launch. The query checks
the selected failure against the replayed events before returning them.
These observations live only for the query. The checkpoint and recording
formats stay the same.

## File and compatibility boundaries

The SQLite schema is private to the binary. The writer uses an indexed
`(kind,start)` key for compressed blocks. Each row has an exclusive end,
a checksum and a payload. There are blocks for the inputs, chart buckets,
events, checkpoints, objective decisions, final report and metadata.
Point lookups use the precomputed checkpoint tick. Event queries also
check the expected block count because gaps between events can be valid.

The writer binds each data block to the engine identifier and input
fingerprint, as well as its kind, bounds and bytes. A checksum detects
accidental changes and a block copied from an unrelated run. It does
not authenticate a sender. Use trusted recordings and a trusted local
process. Inputs can contain private configuration. Keep recordings out
of version control.

On Unix, the writer creates a private temporary file in the destination
directory. After a successful commit it uses a hard link to publish
without replacing an existing path. The destination filesystem must
support hard links. A failed simulation drops the unfinished file.
A hard process kill can leave a hidden temporary file. Each sweep point
commits separately.

Use the same binary to create and inspect a recording. The
[reader](../../src/recording.rs) checks the engine identifier and
recompiles the saved inputs. It cannot translate old documents or
checkpoint layouts. Keep the binary, source inputs and recording
together when preserving evidence for a regression test.

The writer limits a block to 256 MiB uncompressed and compressed payloads
to 4 GiB per file. Recording allows up to 100,000 combined replica and pool
entries. The event buffer holds at most 200,000 rows before a tick boundary.
Use a smaller scenario, fewer detailed events or a different checkpoint
interval if a limit applies. See [measurements](../performance/README.md)
for the costs of these choices.
