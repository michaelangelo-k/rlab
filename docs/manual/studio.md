# Build and inspect a simulation in the browser

In **Investigate**, play a simulation on the service graph. Follow a
failed request to a slow database and inspect its workers and connections
at the instant of failure. Change a copy of the model and compare the
two recordings.

## Start locally

Use Make, Rust (edition 2024), a C compiler for bundled SQLite,
Python 3.10 or later, uv and
[Blood](https://github.com/anomalyco/blood/releases/tag/v0.0.23) 0.0.23
with a WebAssembly-capable Clang and wasm-ld. Set `BLOOD_CC` and `BLOOD_WASM_LD`
to those executables if the system compiler lacks the wasm32 target.
Run this command from the repository root.

```sh
make -C ui run
```

Open the printed address on the same machine. The default is
[127.0.0.1:49175](http://127.0.0.1:49175/). Set `PORT=49176` to change it.
The bridge uses PyYAML 6.0.5. To use an environment that already includes it,
pass `PYTHON=/path/to/python`. Each `make -C ui run` simulates the Black Friday
and Exchange examples. For the ticketing and streaming examples, start
[Grandstand](#follow-a-seat-hold-in-grandstand) instead.

Keep the server on this machine. All tabs connected to the same server
share the workspace and can read each recording’s embedded model inputs.
Use only trusted recordings. To open them, build once and pass their paths.

```sh
make -C ui engine ui.wasm
uv run --no-project --python '>=3.10' --with pyyaml==6.0.5 python ui/bridge.py old.rlab new.rlab
```

Use the menu beside RLab to switch recordings. The last one opens first.
Keep input recordings unchanged while the workspace is open. Only the
operator starting the server can supply recording paths.

## Follow a seat hold in Grandstand

[Grandstand](../../ui/grandstand.py) is a fictional sports platform.
**Build → Starting model** includes **Grandstand · Tickets** and
**Grandstand · Streaming**. Select either to edit a fresh copy. To save all
four recordings with their original scenes, scenarios and invariants,
choose a new directory. This command runs each simulation before starting
the local server. It refuses to overwrite an existing directory.

```sh
make -C ui grandstand GRANDSTAND="$HOME/Grandstand"
```

To reopen the saved set without simulating again, use the same release
binary and run the bridge from the repository root.

```sh
uv run --no-project --python '>=3.10' --with pyyaml==6.0.5 python ui/bridge.py "$HOME/Grandstand/"*.rlab
```

**Tickets** has 364 services and databases in 14 cities, 2,688 journeys
and one success-rate rule per journey. A fan in Toronto asks the ticket
site to hold seats. Four cities add 18 ms of database work from 600 ms
until 1,400 ms. The ticket workload uses detailed recording, 20 ms buckets
and 100 ms checkpoints.

1. Open **Tickets · Slow seat writes**. Choose **Next failure** and
   **Trace failures**. At 699 ms, seven failed operations share a single
   request ID. Open **Toronto · Seat Database · Insert hold**.
2. Drag the request clock back to 678 ms. The box office checks the offer
   and inventory. Hold Manager then asks Seat Writer to save the hold.
   At 687 ms the writer starts waiting for a connection. After 12 ms that
   wait expires. The query never starts.
3. At 699 ms, select **Inspect state at this operation**. All 16 workers
   are busy, 23 operations are queued and Seat Writer has leased all 20
   of its connections. Close the inspector and use **Topology** to see
   which neighboring services the request skipped.
4. Close the request to restore the 680–700 ms interval. **Compare** shows
   the same traffic and rules with the slowdown removed. The baseline
   has zero failed requests. The incident has 1,181.

**Streaming** uses 304 services and databases across 16 cities, 2,080
journeys and 1,024,000,000 incoming requests per run. It groups failures
and records checkpoints every second. In **Streaming · Slow rights checks**,
scrub to 32–33 seconds. Select the failed count and filter by **New York
· Rights Database · Check rights**. The first request in the first group
of 16 reaches Web Licensing from Video Server 01. The rights check times
out after 10 ms. Five cities experience staggered slowdowns. Across the
run, 727,480 requests fail. The baseline has zero failures.

The [saved set generator](../../ui/save_grandstand.py) retains the
workload, graph, seed and limits of Cascade and Backpressure. Each baseline
omits only the scheduled events. Studio displays the city, service and
operation separately. Editable names and exported inputs keep their exact
identifiers. The public trace study retains its source labels.

## Play a recording in Investigate

Recordings open in **Investigate**. The map, inspector and service
rows share one selection. The four timeline tracks always cover
the whole simulation, even when the map shows only one neighborhood.

1. Press Space to play or pause. Drag across the tracks to scrub, or use
   the previous and next buttons to step one interval. With the time
   slider focused, use ← and → to step and Home or End to jump.
   **Next failure** seeks to the start of the next stretch of intervals
   with failed requests, wrapping to the first.
2. Select a service on the map or in the table. Click a point in its row
   to select both the service and the interval. Use **1 hop** to see its
   immediate callers and callees. Select a link to inspect lease grants,
   peak leases, waiters and time at capacity.
3. Use **Queues**, **Pools** or **Failures** to isolate a signal on the
   map. **Traffic** restores the combined view. Blue dashes point along
   connections with recorded lease grants. Purple links reached capacity.
   Amber squares mark callers waiting for leases, amber rings mark work
   waiting for workers and red marks failed operations. The dashes show
   direction and relative activity. Their speed does not measure latency.
4. Pause to rank the service rows at the cursor. **Full run** switches
   outcome and failure counts to recording totals. **Heatmap** switches from
   bar height to shading. Each row has its own scale. Compare numbers
   across rows and hover over the chart for exact counts.
5. Choose **Inspect state** to open the state inspector alongside the map.
   **Capacity** shows the selected service's workers and connections.
   To go straight to a failure, click the first failure under an operation
   in the service details. This shortcut covers the full recording.

The **Pressure** tab lists services and connections that queued work,
hit capacity or had a failed operation. Select a row to jump to the
start of the current episode. During a quiet interval the row points to
the next onset or, after the last episode, the most recent one. An onset
marks the start of the recording interval that contains it. Drag the
divider above the play controls to resize the table. Use **Services**
to put the space back into the map.

### Read an interval

Each interval includes its start and excludes its end. Playback moves
the cursor continuously. The readings change at interval boundaries.
The last interval can include replies after arrivals stop.

| Track | What it counts |
| --- | --- |
| Requests | External requests that started in the interval |
| Peak queue | Largest worker queue on any one replica |
| Saturated links | Caller-to-destination connections where at least one replica's pool spent time at capacity |
| Failed requests | External requests that ended in failure in the interval, including earlier arrivals |

**Outcomes** includes failed operations. A failed read can also fail an
issuer and an edge request. Use **Failed requests** for user impact.
A lease grant can precede a refused connection. Use the link inspector
to distinguish grants from occupied slots.

Counts sum across replicas. For busy workers, queue depth, occupied leases
and pool waiters, Studio shows the highest replica peak in the interval.
**Full** shows the longest time any one replica spent at capacity in that
interval. Peaks can occur at different times. Use **Inspect state** for
the settled state at a particular millisecond.

### Timing trials

For [calibrated recordings](../reference/api.md#read-calibration-evidence)
click the trial number above the map to compare failed request counts
with the baseline for each timing assumption and seed. The graph and
request history describe only the selected execution. A conditional
vulnerability depends on the assumptions. The share of trials that
fail is not an outage probability.

Studio preserves the original calibration scene separately when editing
the deployment. Changing the calibration workload, seeds or assumptions
causes a new fit. Keep the original binary with old recordings. To use
them with a different recording format, rerun the model on that engine.

## Follow a request on the map

1. Click a red spike in the **Failed requests** track. If you've already
   scrubbed to the interval, click the failed request count or choose
   **Trace failures**. The list shows failed operations, 50 rows at a time.
   Use **Failure route** to focus on one route such as `nyc_rights.read`
   or choose **All routes** to clear a service's filter. Filter by **Failure
   type** to separate timeouts and refusals from downstream failures.
2. Select a row. **Topology** highlights the request on the service map.
   **Call tree** separates calls to the same service and shows which
   operation started each one. The list orders operations by start time.
   Two failures at the same millisecond can belong to different requests.
3. Click a highlighted service or link to cycle through its calls. Select
   a row in the list or waterfall, then use ← and → to step through the
   operations. Scrub the request clock or use **Play request** to see
   which calls overlapped. Playback stretches short intervals so you can
   follow them. When all events share one tick the waterfall shows event
   order and the request clock stays fixed.
   Choose **Inspect state at this operation** to check workers and pools
   at that point. Close the state inspector to continue following the request.
4. Choose **← Failures** to investigate another row. Close the request
   with **×** or Escape to restore the map and its original interval.

**Detailed recordings** keep each failed operation. **Grouped recordings**
combine failures of the same kind on one route in one millisecond. Select
a group to follow its first recorded request. RLab replays that request
from a checkpoint and verifies the selected failure. The path describes
one member of the group. Other members can have different callers or
retry histories. **Metrics-only recordings** lack the checkpoints needed
to follow a request.

## Watch pressure build and clear

Choose **Build** and pick one of these examples under **Starting model**.
Choose **Run…**, review the recording settings, then **Run simulation**.
Both examples use synthetic demand. The inputs specify the slowdowns.
RLab computes the queues, timeouts and recovery.

### Backpressure

[Backpressure](../../ui/backpressure.py) offers the same 1,024,000,000
requests as the [broadcast experiment](#investigate-a-billion-requests).
Five regional rights databases slow down in stages, starting in New York
at 22 seconds and reaching Atlanta at 42 seconds.

1. In **Investigate**, search for `nyc_rights`. Scrub from 21 to 26 seconds.
   The database rises from 32 busy workers to 72 of 72, with 24 reads
   queued. Select the link from `nyc_web`. All 48 leases are busy at
   peak and 16 more operations wait for a lease.
2. Select `nyc_web`. The issuer's worker queue fills too. Return to
   `nyc_rights`, click **First timeout** and choose **Impact** in the
   state inspector. At 32,006 ms, the recording shows 16 timed-out reads,
   eight downstream failures at each issuer and one at each of the 16
   edge license routes.
3. Choose **Follow on map** at that timeout. You can also find this
   request from the map at 32–33 seconds. Open **Trace failures**, filter
   to `nyc_rights.read` and select **First of 16** at 32,006 ms. This
   request traveled from `nyc_edge_01.license` through `nyc_web.issue` to
   `nyc_rights.read`. The timeout on that read failed both callers.
4. Close the request. Compare 44 and 46 seconds. New York's queues
   clear while Atlanta's build. At 66 seconds, all worker queues and
   pool waiters have cleared.
   Demand continues at 10,240,000 requests per second. The five regions
   share a scheduled slowdown. The propagation from a database to its
   callers happens within each region.

### Cascade

Choose [Cascade](../../ui/cascade.py) and enable **Record individual
operations for tracing** before running. Four Exchange catalog databases
slow down from 600 to 1,400 ms. Choose **Next failure**, then **Trace
failures**. Select **Acquire timeout** on `yyz_catalog.reserve` at 699 ms.
In **Call tree**, follow the branch from `yyz_web.reserve` to the catalog.
After a 12 ms wait for a lease, the timeout fails six upstream operations
on the same tick. Close the request and inspect `yyz_catalog` at
700–750 ms. Its 16 workers are busy and 24 reads are queued. Scrub past
1,400 ms to watch the backlog drain.

## Trace a path through the service graph

Open the [Alibaba study](trace-study.md) in **Investigate**. Choose **Observed**
for 67,911 sampled calls across 1,896 directed links. Choose **Simulation**
for the 1,297 configured connections in the original P95 and Peak recordings.
Recordings without a matching study show the simulation directly.

Drag to pan. Scroll, pinch or use **+** and **−** to zoom. Click the
percentage to fit the graph. Press **/** to search, Enter to select the
first result and Escape to go back. The index provides a keyboard route to
the services and their incoming and outgoing links.

### Find a shared dependency

1. In **Observed**, sort by **Callers**. Select `MS_27421` and choose **1 hop**.
   The rail shows all 117 incoming links. Wider lines carry more calls.
   The largest caller sent 750 of the 2,646 calls. The list includes the
   smaller links whose names cannot fit on the diagram.
2. Select **2 hops** to follow callers upstream or callees downstream.
   **Both ways** combines those sets. A second caller of a shared dependency
   only appears if a directed path also reaches it within the selected depth.
3. Use **×** in the inspector to return to the service index. Drag across
   **Sampled calls** to include calls whose start falls in that range.
   The start is inclusive and the end exclusive. Click the time range to reset.
   The service table follows the selected range.
4. **Min calls** and **Any ≥100 ms** filter entire links within the interval.
   With the full sample, a minimum of 20 keeps 286 links carrying 61,101 calls.
   With a minimum of one, the slow filter keeps 69 links. Select
   `MS_51052 → MS_58423`. Of 138 calls, 20 were slow across 19 distinct
   traces. The p99 uses all 138 observations. Open a trace and Studio selects
   its longest matching call in the interval.

Service size reflects calls sent and received in **Observed** and link
count in **Simulation**. In the sample a dot flags a service on a call
lasting at least 100 ms.
The map groups services by undirected affinity using the square root of
observed call counts or equal weights for configured links. Colors repeat.
These groups describe connectivity. They do not identify owners or deployments.
The full map keeps its layout when filters change.

### Verify a route against recorded calls

Clear the filters. Select `MS_46584`, choose **Find path** and enter
`MS_21883`. Twelve shortest paths connect them in three hops. The graph
combines observations across requests. **Recorded paths** shows the eight
that appear end to end across 24 distinct traces. A trace can cover more
than one path.

Select the route through `MS_53701` and `MS_56376`, then open `T_16282251289`.
The waterfall highlights the three linked calls. At each hop the trace,
parent RPC ID and both endpoints must agree, and every start must fall in
the selected interval. For repeated instances the viewer selects the chain
with the longest first call. Its 507 ms includes the child's 504 ms.
Use **← Investigate** to return. As a control, the five-hop route from
`MS_46584` to `MS_55085` has no matching chain in this sample.

**Simulation** shows configured paths. Two successive links can belong to
different journeys. Select a link to inspect the protocol, pool, timeout
and retry limit. Select a caller operation to open its recorded telemetry.
Use **Edit service** to change a copy. Queries read existing data
through the local bridge and leave recordings and simulation rules intact.

## Follow a spike across services

Start with the [Alibaba trace study](trace-study.md). It pairs sampled
production calls with two RLab experiments. **Observed** keeps the
source clock, identifiers, response times and incomplete call trees.
**Simulation** reads RLab's recorded clock. The two views share
a service selection. They have separate time cursors because the experiment
changes when demand arrives.

1. Choose **Investigate** and **Observed**. Select a range on **Sampled calls**.
   Rank the rows by **Calls** or **≥100 ms**. Reset the time range to see
   each service's p99 round-trip time over the full sample.
2. Press **/** and find `MS_46825`. Choose **1 hop** to restrict the
   table to this service and its direct neighbors. Each call appears on
   both endpoints. The overview counts it once. The service's response
   times cover both directions, including calls hidden by link filters.
3. Open the service's trace list and select `T_21915432593`. Of 502 calls
   in this trace, 500 have a matching parent. Filter for `MS_33001` and
   choose **Zoom to span**. A hollow point preserves a recorded zero.
   Drag on the overview to inspect another range, or follow the parent
   references. Use **← Investigate** to return.
4. In **Simulation**, search for `MS_24560`. Compare the two recordings
   using the menu beside RLab. Configured peers describe the model.
   This cache receives direct demand. Follow the first queue failure under
   its operation in Peak to see exactly which worker budget ran out.
   The route table always covers the full run. Each failed child may also
   fail its caller. Use incoming request counts for end-user impact.
5. In the state inspector, select a failure time to see workers and pools
   at that millisecond. Large recordings show up to the first 16 recorded
   failure groups for the selected operation. Choose a route for telemetry
   or select a caller for its lease and idle counts. **Build** opens
   an editable copy. Closing it leaves the source sample untouched.

The local bridge reads recorded outcome buckets in bounded batches.
For each actor it reconciles completions and failures against the report.
Large recordings can take several seconds to index on first use. Studio
renders only the visible rows and a small scroll buffer.

## Investigate a billion requests

Two license issuers share a rights database in New York. Its reads
normally take 2 ms. During a live final, what happens if they take
5 ms for two seconds? How many sessions would cover the requests in
flight? Would that also cover both client pools?

Use the tools above and run this command **instead of** the quick start.
The three recordings take about 1 GiB together. The server prints the
local URL once all three simulations have finished.

```sh
make -C ui billion
```

The [Broadcast model](../../ui/broadcast.py) simulates 16 markets.
Each has 16 HTTP edge services, a web issuer, a TV issuer and a PostgreSQL
database. Each edge receives 40,000 requests/s across eight routes. Seven
routes finish at the edge. For each of the 1,000 license requests/s, the
edge calls its issuer, which reads the rights database. The model tests
capacity and availability. It does not simulate media bytes or licensing
logic.

Each run offers 2,048 streams for 100 virtual seconds with seed 3207.
The 288 services and 16 databases handle 1,024,000,000 external requests.
The 25,600,000 license requests add two operations each, giving
1,075,200,000 starts. All 2,080 HTTP journeys have a 99.9% availability
objective in ten-second windows. Only the New York session limit changes.

| Sessions allowed | Peak open | Failed requests | Failed checks |
| ---: | ---: | ---: | ---: |
| 64 | 64 | 6,400 | 20 |
| 80 | 80 | 0 | 2 |
| 96 | 80 | 0 | 0 |

1. On the 64-session recording, choose **Inspect state**, then **First
   refusal**. At **40,004 ms**, 64 of 112 workers are busy. Each chart bucket
   covers a second. Two buckets contain 3,200 refusals each.
2. Select **Zoom to 1 ms**, then **Pin time** and step back once.
   Both issuers already hold 32 leases each. At 16 new reads per ms,
   five overlapping batches need 80 sessions. With only 64, one batch
   in five is refused. Across 2,000 ms that is 400 batches of 16.
3. Return to **First refusal** and open **Impact**. The same millisecond
   contains 16 refused reads, eight failures per issuer and one failure
   per edge license route in New York. These are operations on the same
   request paths. Adding the rows would count a lost request three times.
   The final columns cover the whole run, with p99 for successful calls.
   Select an entry to explore its modeled dependencies. To check which
   caller sent the first refused read, use **Follow on map** from the
   refusal and choose **Call tree**.
4. In the state inspector, open **Index** and select `nyc_edge_01.license`
   under **Checks**. Of the 10,000 starts from 40 to 50 seconds, 400
   failed. That route succeeded 96% of the
   time in this window. Across all requests in the run, the failure rate
   was only 6.25 per million. The decision at 50,001 ms follows the
   last reply in the window.
5. Choose **First refusal**, then **Final · 80 sessions** from the
   recording menu. **Compare** keeps the same database in view. No
   requests failed, but the database reached its limit and the two
   pools could together reserve 96 sessions.
6. Select **Final · 96 sessions** and **Compare** again, or choose
   **Edit model**, set **Sessions per replica** to 96 and use **Run…**.
   Peak usage remains 80 and both remaining checks clear. Successful
   New York reads still have a 5 ms p99. This result applies to this
   simulated workload and the configured pool ceilings.

The quick start also offers **Broadcast** in **Build** under **Starting
model**. **Run…** previews incoming volume before execution. Fixed
rates use the active interval and carry fractional arrivals separately
for each stream. Variable rates show an exact total only if their lower
and upper bounds agree. The preview excludes downstream attempts.
Only completed recordings provide measured outcomes.

## Explain a lost request

1. Choose **Exchange · Lookup × 3**, then **Inspect state**. Open **Index**
   to see separate counts of external failures, failed checks and routes
   with failed attempts. A single request can generate several failed
   attempts. Press **/** to search the current list. Use the up and down
   arrows and Enter to open a result, or select **First refusal**.
2. **Capacity** shows the first refusal at 875 ms on `nyc_catalog.reserve`.
   Inspect the two clients. Of 40 open sessions, 13 are idle. A new
   connection can be refused even with only 27 of 80 workers busy. Lighter
   tiles in each client's color represent idle sessions. The picture counts
   slots and does not track physical session identities over time.
3. **Trace** follows request 132955 from `nyc_mobile.reserve` at 866 ms.
   It shows 13 operations, including cancellations and a connection
   refusal with zero elapsed time. Select a row to inspect that route at
   the recorded tick. **Dependencies** shows possible paths in the scenario.
   Attempt totals cover all paths to each route. They cannot establish
   which path a request took.
4. Choose **Pin time**, then step with the left or right arrow. Add Shift
   for ten milliseconds. Click or drag either chart to move both. Read
   changes from the pin beside the settled counts. **Show full run** includes
   drain time. Play advances one displayed bucket at a time. Inspector gauges
   show the last settled value and counters total the bucket. A refusal
   within a tick can coexist with free sessions at its end.
5. In **Index**, select **Checks**. Search for `nyc_mobile.reserve` and
   inspect the failed success target. **Edit rule** opens the matching
   invariant. Checks on configuration have no event time. Missing samples
   are identified separately.
6. Use **Explore** to inspect the scene, offered traffic, scheduled calls,
   failure events, telemetry or engine capabilities. Choose a metric, its
   dimensions and statistic. An interval row seeks to its start. Select a
   point on the plot to seek within it. A dash means no observation.
   Command or Ctrl + K finds views, services and individual routes.

## Test a change

Return to **First refusal** and select **nyc_lookup** in the client pools list.
Choose **Edit nyc_lookup**, set **Replicas this run** to 2, then select
**Run…**. Review the scenario and replica values before **Run simulation**.
The editor creates another local recording. Choose **Inspect state** to
check the same service and millisecond in the new recording.

Choose **Compare**. Confirm that workload, seed and rules match. The
database peaks at 34 open sessions in the two-replica run. The same 33,156
requests complete without an external failure and the 31 failed checks
clear. This result applies to this workload and seed.

The [Exchange generator](../../ui/exchange.py) creates 336 services,
28 PostgreSQL databases, 518 connections, 2,912 routes and operations,
448 traffic streams, 2,688 journeys and 2,688 availability objectives.
Fifteen timed events include an extra 18 ms at the New York catalog from
800 to 1,200 ms. The two-second workload uses seed 8102. The bridge sends
the generated inputs through the regular simulation API.

For a separate control, choose the [Black Friday example](../examples/black-friday.md).
Search holds 300 sessions with 15 replicas. All 400 slots are occupied
at 1,014 ms. Four opens fail at 1,015 ms. Simulate 14 search replicas.
The peak still reaches 400 and checkout has zero failed quotes.

## Construct a model

Choose **Build** to work on a copy. The starting-model menu offers the
recorded inputs, examples, an empty model and a Studio export.

- **Scene** adds services and PostgreSQL databases. Set replicas, workers,
  queue policy and endpoints. Drag a service port to its destination or
  activate the port and select a name. Inspect pool sizes, timeouts,
  network delays and retry settings on the connection. **Fit all** shows
  the whole scene. **Focus** isolates the selection and its neighbors.
  Use arrow keys to navigate the overview and Enter to focus an actor.
  In **Timing input**, choose **Local work** for time the operation spends
  doing its own work or **Measured response** for an observed duration
  that can already include dependencies. Set the measurement boundary.
  Edit existing named percentiles in the form. Add or rename their
  shorthand keys in **Source**.
- **Scenarios** sets the duration and seed. Add traffic, declare journeys
  and their downstream calls, and schedule events. Drag along a traffic
  or event lane to set its interval or type the times in the inspector.
  Naming a call lets other steps wait for it. For measured timings,
  select the **Calibration baseline** scenario. Under **Advanced**, choose
  the seeds, dispatch lead percentages and correlation assumptions.
- **Invariants** adds objectives for a route or operation. Filter a large
  list before using **Edit matches**. The preview counts changes across
  every matching page. Undo restores the whole batch. Review the changed
  model before simulating it.
- **Source** edits the three YAML or JSON inputs directly. **Open file**
  replaces the selected draft document. The visual editor serializes
  changed documents and can remove comments and formatting. Keep the
  originals. For a scene with measured responses, **Pin as baseline**
  freezes the deployment in a read-only **baseline_scene.yaml** tab.
  **Unpin baseline** removes that reference. **Export model** includes
  the pinned scene when present, the three input documents and replica
  settings. Use **Import model** to reopen them.
- **Validate** checks configuration. A finding can still be simulated.
  Invalid input stays available for correction. **Cancel run** requests
  cancellation for this job. An already finished job keeps its result.

## Data and limits

Drafts and their undo history live in this tab until reload. The loopback
process accepts fixed actions and invokes [rlab api --stdio](../reference/rpc.md)
for validation, simulation, replay and statistics. It writes temporary
inputs and retains new recordings until normal shutdown. Ctrl+C stops it.
Tabs share the local recordings. Use the CLI to keep recording files or
run longer experiments. Only open trusted local inputs.

The workspace accepts up to 20 runs including the examples, 4 MiB per
document and 16 MiB per request. Queries and small simulations have a
120-second limit. At 10 million or more possible incoming requests,
Studio allows 30 minutes per run, defaults to grouped replay and uses
one-second buckets with 200 ms checkpoints. At a minimum of one billion
incoming requests, Studio uses grouped events to limit archive size.
The engine stops at two billion operation starts, including downstream
attempts. Studio rejects a run up front if the incoming requests alone
would necessarily reach that limit.
Blood compiles the typed views, diagrams and charts to WebAssembly.
The browser host handles events, filtering, local editing and requests.

To follow a failure on the map, RLab checks up to 64 checkpoints for
the start of the request. Replay covers at most 10,000 ticks and 10,000
request events. If replay cannot cover the request, a detailed recording
can still show its saved events with a warning that caller links are
unavailable. Studio never infers those links from shared timestamps.
Grouped recordings need a successful replay to show the request.

Metrics-only recordings lack exact frames. In the state inspector,
**Impact** groups failures on all routes for the selected millisecond.
Counts come from the first 10,000 failure rows. With individual operations
recorded, **Trace** displays up to 10,000 events and
flags incomplete results. If a request fits in one tick, the horizontal
axis shows event order. Multiple rows at the same tick and route open
the same settled state. Details show up to 30 live operations and up to
100 failures on the selected service from the first 10,000 failure rows
at the tick. The refusal counter includes warm-up opens.

For fewer than 64 actors, the session diagram requires reconcilable client totals, short labels,
up to 900 slots, two clients and 16 replicas per client. Other selections
use resource totals and replica rows. The small scene diagram under
Explore displays up to five neighbors per side. The lists include all.

## Verify the workspace

Use Node 22.18 or later for the JavaScript checks. Run
`make -C ui check`. To exercise the complete browser flows, use
a Python environment with PyYAML 6.0.5, Playwright 1.60.0 and its Chromium
build installed. Run `make -C ui browser PYTHON=/path/to/python`.
The suite builds a model from scratch, exercises cross-page edits,
checks all three Broadcast capacities on a short interval, verifies the
full request forecast, reruns Exchange, cancels a job, imports files
and checks narrow layouts. It also checks time ranking, clearing an empty
search and returning from an observed trace. Use the billion target for full execution.
