# Build and inspect a simulation in Studio

Studio opens a local model editor or plays recordings made by RLab. Use it
to compare a proposed change with a pinned deployment, trace an affected
request and replay the result under other traffic patterns.

## Start locally

From the RLab project root use Make, Rust (edition 2024), a C compiler
for SQLite, Python 3.10 or later, uv and
[Blood 0.0.23](https://github.com/anomalyco/blood/releases/tag/v0.0.23).
Set `BLOOD_CC` and `BLOOD_WASM_LD` to a WebAssembly-capable Clang and
wasm-ld if the system compiler lacks the wasm32 target.

```sh
make -C ui run
```

Open the printed address on this machine. The default is
[127.0.0.1:49175](http://127.0.0.1:49175/). Set `PORT=49176` to change it.
Pass `PYTHON=/path/to/python` to use an environment with PyYAML 6.0.5.

The page sends model text and selections to the loopback bridge. The
bridge writes temporary inputs and invokes the Rust stdio API. Recordings
made in Studio last until the server exits. The draft stays in the tab.
**Export model** downloads the three documents, the selected scenario,
replica choices and any pinned scene as JSON. Use **Import model** to
reopen that draft. Keep a recording by creating it with the [CLI](cli.md)
and passing it to Studio at startup.

## Reproduce the timeout comparison

The [timeout example](../../examples/timeout/) sends 1,000 requests over
one second. At 400 ms the receiver slows from 4 to 7 ms for 200 ms.
The proposed change shortens the caller's timeout from 10 to 5 ms.
The fixed scene sets it to 8 ms. Both comparisons use the same baseline.

```sh
make -C ui engine ui.wasm
runs=$(mktemp -d)
example=examples/timeout
for version in proposed fixed
do
  target/release/rlab run "$example/$version.yaml" \
    "$example/scenarios.yaml" "$example/invariants.yaml" \
    --scenario slowdown --baseline-scene "$example/scene.yaml" \
    --record "$runs/$version.rlab" --bucket 50ms --checkpoint 100ms \
    --json > "$runs/$version.json" || test "$?" -eq 1 || exit 1
done
uv run --no-project --python '>=3.10' --with pyyaml==6.0.5 python ui/bridge.py \
  "$runs/proposed.rlab" "$runs/fixed.rlab"
```

Choose **proposed** in **Recording**. On the steady run, 200 requests
fail during the slowdown. Open the regression beside **Traffic patterns**
to see the objective, the pinned and proposed failure counts, matched
runs and interval. Choose **Inspect recorded example** for the selected
witness. Studio checks when the failed attempt on that route **started**.
Each retry has its own start time. A retry starting at 10 ms belongs to
the 10–20 ms window even if the original attempt started at 5 ms.
Studio uses the exact times from the recording before rounding for
display. It opens the failure even if the attempt finished after the
window ended.

Here `api.submit` starts at 400 ms and fails at 405 ms. If the baseline
also had failures in that window, Studio requires a matching request that
newly failed. When Studio cannot identify an example from the first page
of failures, **Inspect window start** opens the window's first instant.
A witness from another run opens in
**Traffic patterns**.

![Matched failures and the recorded first timeout](../screenshots/traffic-patterns.png)

## Play a recording in Investigate

Press play or drag the simulation clock. The top strip counts arrivals
and caller-visible failures. Each service row counts operation outcomes.
One failed request may therefore turn several services red. The map shows
directed links, with motion driven by lease grants. Use **Queues**,
**Pools** or **Failures** to isolate pressure. Choose **Next failure**
to move to an affected interval.

Select a service or link to see peaks and totals for the interval. Pools
are separate per client replica, destination and protocol. An arrow may
represent both HTTP and PostgreSQL. Its grant count combines traffic.
Each pool row shows its own grants, peak leases and capacity during playback.
The Index lists mixed actors under both HTTP services and databases.
**Inspect state** shows the worker and queue state at the selected time.
A PostgreSQL session can remain open while idle. The client's outstanding
request count changes at dispatch and when the caller finishes.

## Follow a request on the map

Choose **Trace failures**, filter by route or reason, then select an
operation. A window from 4.75 to 5 ms includes failures at 4.75 ms
and stops before 5 ms. **Inspect state** settles the system at the selected
fractional millisecond. The request panel links the operation to its caller,
retry and receiver events. **Call tree** gives each operation its own
position, even if siblings called the same service. Step between
operations or play the request in slow motion. The chart and map keep
the wider interval in view.

In the proposed timeout example, choose the first `orders.write` timeout.
The request starts at 400 ms. The caller times out at 405 ms and the
receiver continues until 407 ms. The waterfall shows the two extra
milliseconds as a dashed line. With **fixed**, the 7 ms response arrives
inside the 8 ms timeout. The steady run has zero failed requests.

## Check the other traffic patterns

**Traffic patterns** lists executed runs under Steady, Random and Bursty
traffic. Each row represents one timing model and one set of arrivals.
Select a row to compare failed requests, new failures and recoveries in
that run. The timing model shows the proposed latency curve and
correlation. Expand it to see the baseline assumptions, measured
percentiles and fit. If the proposal changes measurements, its
percentiles appear separately. Targeted checks of specific
gaps sit outside the representative counts. The paired summary splits
regressions into representative and targeted counts.

When a disconnected part of the model lacks enough observations to fit,
Studio marks the recording **Partial** and lists the excluded routes next
to the run evidence. Request and failure totals cover only the included
traffic. An excluded route with zero recorded failures has no observations.

**Replay this run** asks Rust to recreate that run using the recorded
inputs, replica choices, baseline and run ID. It creates a separate
recording, or reopens the existing one for that ID. The original remains
available. Missing evidence, rejected timing models and skipped runs
appear separately. See [matched execution](../architecture/paired-execution.md)
for the scope of each conclusion.

**Compare** places two recordings side by side. Read the engine's
qualification above the values. When RLab pairs individual requests,
it shows new failures and recoveries separately. Five failures in each
recording can include three new failures and three recoveries.
**Changed objective windows** lists the intervals where checks began
or stopped failing. Equal totals alone establish only the net change.

**Explore** exposes the scene, capabilities, journeys, events and
recorded metrics. A display
interval may contain many distinct operations. Request inspection uses
their logical identities independently of the displayed precision.

## Author a model

1. Open **Build** or start without recordings. Choose a blank draft, an
   example or an imported model. Editing a recording creates a copy.
2. In **Scene**, add services. Each actor may have HTTP routes,
   PostgreSQL operations or both. Add a connection for each protocol a
   client uses to reach a destination. Give each receiving operation a
   **Response latency (ms)** map. Enter the percentile names you have,
   such as `p89`, and the corresponding full response times. A new
   operation starts with no measurements.
3. Choose **Pin as baseline** before editing the proposed deployment.
   The pin freezes replica choices by stable actor ID. Keep IDs across
   renames. **Source** shows the pinned scene separately.
4. Set the workload and events in **Scenarios** and add objectives in
   **Invariants**. The selected scenario follows its name if declarations
   move. If it disappears, make a new selection. Bulk changes apply to
   all matches, including other pages, and undo together.
5. Choose **Validate** or **Run…**. Select the scenario and replica counts.
   Rust supplies the field schema, scenario inventory and validation.
   **Run simulation** creates a local recording. **Cancel run** keeps the
   draft. A failed calibration displays the reason when no recording exists.

The timeline accepts `ps`, `ns`, `us`, `µs`, `ms`, `s`, `m` and `h`.
Drag a workload or event to select a fraction of the scenario duration.
The form editor preserves decimal text and rejects duplicate keys, aliases,
anchors and explicit tags. **Source** lets the user inspect the three
documents directly. See the [capability inventory](../reference/capabilities.md)
and [actor fields](../reference/actors.md).

## Trace a path through the service graph

Search for a service, filter its callers or callees and choose **Find path**.
A configured path describes possible calls. With an attached [trace
study](trace-study.md), **Observed** shows sampled calls on a separate
clock. **Recorded paths** requires matching trace IDs, parent spans and
service endpoints. The observed graph never changes simulation decisions.

## Verify Studio

`make -C ui check` builds the release engine and WebAssembly module, checks
Blood, runs the JavaScript tests with Node and exercises the bridge against
real recordings. The full verification gate uses `make -C ui browser`.
Have Blood on PATH and set the compiler variables above. On a new host install
the matching Chromium build once with
`uv run --no-project --python 3.13 --with playwright==1.60.0 playwright install chromium`.
The Makefile provisions PyYAML and Playwright with uv. Use `BROWSER_PYTHON`
for an existing environment with the same packages. The browser tests
create a model, retain a selected scenario, inspect a paired regression,
replay another traffic pattern and return to the original recording.
