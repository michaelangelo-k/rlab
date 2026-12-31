# Why does a CI retry break releases and clones?

The [review](../../README.md#what-a-review-looks-like) follows a PR that
retries pipeline planning once after a 30 ms delay. Retrying the whole
plan repeats a signature check that already succeeded. Retrying only the
failed compilation avoids that work. Either way, every recovered build
needs a workspace.

| First Steady run | Plans | Compilations | Signature checks | Workspaces | Failed requests |
| --- | ---: | ---: | ---: | ---: | --- |
| Original | 7 | 7 | 9 | 1 | Six CI dispatches |
| Retry planning | 13 | 13 | 15 | 7 | Release and clone |
| Retry compilation | 7 | 13 | 9 | 7 | Clone |
| Retry planning, limit tree reads | 13 | 13 | 15 | 7 | Release |
| Retry compilation, limit tree reads | 7 | 13 | 9 | 7 | None |

**Duplicate verification delays release signing.** Planning waits for
both compilation and signature verification. In the first build,
verification finishes at 23.5 ms. A template read times out at 26 ms.
Planning starts again at 56 ms. The repeated checks occupy six key
workers alongside a push and a package install. At 65 ms release signing
is queued. It starts too late. Its caller gives up at 81 ms and the
detached work finishes at 84 ms.

**Recovered builds compete with clones.** Even if only compilation
retries, all six builds still need workspaces. At 95 ms their tree reads,
a diff, a search and a migration occupy all nine pack-index workers.
The clone's tree walker reads the root before requesting a bitmap. The
lookup succeeds. The bitmap call times out at 109 ms, cancelling its
database read.

The agent moves the retry to the compiler client and limits
`sparse-checkout → trees` to one connection. At 95 ms five requests now
wait for a lease inside CI. Only five pack-index workers are busy. The
slowest dispatch takes 202.2 ms, up from 111.5 ms with the proposed PR.
The dispatch budget is 550 ms. Check that tradeoff before accepting the
change. The limit applies per client instance. Adding checkout replicas
would increase total concurrency.

## Eight journeys

The [scene](../../examples/forge/scene.yaml) has 111 HTTP services running
on 118 instances and 13 PostgreSQL databases. Studio counts all 124
services. In the first Steady replay of the original deployment, every
HTTP service returns at least one successful response. The jobs use 160
caller–target pairs and share 18 HTTP services across entry points.

Each row follows one successful request in that recording. Read across
from the entry through seven nested HTTP calls to one PostgreSQL query.
The final column counts **all** calls below the entry, including parallel
branches. For example, the clone makes 53 calls and reaches a depth of
eight. The external request itself is excluded.

| Entry | HTTP services on one deepest path | Database | Calls |
| --- | --- | --- | ---: |
| CI dispatch | ci-plan → compiler → includes → template-source → ancestry → refs → namespace | ref-store | 58 |
| Push | quarantine → hooks → branch-rules → signer → signatures → keys → key-access | auth-store | 48 |
| Release | release-manifest → provenance → predicate → envelope → attestations → keys → key-access | auth-store | 37 |
| Package install | dependency-graph → lockfile → integrity → certificate → signatures → keys → key-access | auth-store | 34 |
| Diff review | diff-engine → rename-detect → path-pairs → directory → trees → tree-walker → root-parser | object-store | 51 |
| Search | snippets → revision → symbol-map → path-resolver → trees → tree-walker → root-parser | object-store | 46 |
| Migration | copy-plan → exporter → archive → submodules → trees → tree-walker → root-parser | object-store | 43 |
| Clone | negotiation → reachability → frontier → bitmap-reader → trees → tree-walker → root-parser | object-store | 53 |

The [call graph](../../examples/forge/scenarios.yaml) specifies 162
required calls. Of these, 46 wait for prerequisites and 19 issue multiple
copies. The six recovered dispatches each make 83 calls under the PR.
The failed release and clone stop after 32 and 30 calls respectively.
Use the [request inspector](../reference/api.md) to follow parent IDs
and count attempts for each root, including retries.

## Reproduce the comparison

Start in the RLab project root with Rust, uv and jq. The following
commands copy the three inputs to a temporary directory. Each variant
changes one or two clients in the same scene.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
work=$(mktemp -d)
cp examples/forge/*.yaml "$work/"
cd "$work"
uv run --with pyyaml==6.0.5 python - <<'PY'
from pathlib import Path
import yaml

for name, narrow, slots in [
    ("proposed", False, 16), ("control", True, 16),
    ("cap", False, 1), ("two", True, 2), ("fixed", True, 1)
]:
    scene = yaml.safe_load(Path("scene.yaml").read_text())
    clients = {(a["name"], c["target"]): c for a in scene["actors"]
               for c in a.get("connections", [])}
    edge = ("ci-plan", "compiler") if narrow else ("dispatch", "ci-plan")
    clients[edge]["retry"] = dict(max_attempts=2, backoff="fixed", initial_delay_ms=30)
    clients["sparse-checkout", "trees"]["pool"]["size"] = slots
    Path(name + ".yaml").write_text(yaml.safe_dump(scene, sort_keys=False))
PY
```

Record each comparison against the same baseline. Expect exit 1 even
when every external request succeeds. The fixed version still records six
template timeouts and seven instances of the checkout pool filling up
in the first Steady run.

```sh
for v in scene proposed control cap fixed two
do
  rlab run "$v.yaml" scenarios.yaml invariants.yaml --baseline-scene scene.yaml \
    --record "$v.rlab" --bucket 10ms --checkpoint 100ms --json > "$v.json" || test "$?" -eq 1 || exit 1
  echo "$v"
  jq '.[0] | {requests, failed_requests, attempts: [.routes[
    "ci-plan.prepare","compiler.expand","signatures.verify","workspace.materialize"
  ].attempts], failures: [.routes["release.publish","clone.fetch"].failures]}' "$v.json"
done
```

For the first five versions the selected recording shows the first
Steady run. For `two` RLab selects a Random run that exposes a regression.

To check the depth of the original clone, inspect its live requests
at 90 ms. Follow the parent IDs from the database back to the entry.
The nine operations form eight edges. The dependent bitmap call has
yet to start.

```sh
rlab inspect scene.rlab --at 90ms --json |
  jq '.[0].snapshot.requests | map(select(.root == 307)) | sort_by(.id) | map([.id, .parent, .route])'
```

Open `proposed.rlab` in [Studio](../manual/studio.md). Choose **Next
failure** and **Trace failures**. Select `keys.sign` and inspect state
at 65 ms. For the clone, select `pack-index.bitmap` in the next failure
and inspect 95 ms. The two snapshots precede the timeouts.

```sh
for v in proposed control cap fixed
do
  echo "$v"
  rlab inspect "$v.rlab" --at 65ms --json |
    jq '.[0].snapshot.actors["keys-0"] | {busy, queued}'
  rlab inspect "$v.rlab" --at 95ms --json |
    jq '.[0].snapshot.actors | [.["pack-index-0"].busy, .["sparse-checkout-0"].pools.trees.waiting]'
done
```

## Does every service affect a request?

Start with the combined fix and keep the template stall. Add 20 ms of
processing to one HTTP service at a time for the whole burst. Compare
the eight entry routes with an unmodified replay of the fix.

| Effect of slowing one service | Services |
| --- | ---: |
| At least one external request fails by 299 ms | 89 |
| No failure, but an entry route's p99 changes | 18 |
| Same final p99, but fewer dispatches complete by 264 ms | 4 |

The last four are `dispatch`, `ci-plan`, `workspace` and `sparse-checkout`.
The dispatch at 200 ms normally finishes at 263.5 ms. Slowing any one
of those services leaves six of seven complete at 264 ms. By 299 ms
all seven finish and the slowest dispatch time is unchanged.

To repeat this check, append one [event](../manual/scenarios.md#events)
to a copy of the scenario. Here is the dispatch check for `workspace`.
For the full set, substitute each HTTP service and compare all entry routes.

```sh
cp scenarios.yaml probe.yaml
echo '      - {target: workspace, at: 0ms, duration: 300ms, extra_ms: 20}' >> probe.yaml
for input in scenarios.yaml probe.yaml
do
  for t in 264ms 299ms
  do
    rlab replay fixed.yaml "$input" invariants.yaml --scenario template-stall --at "$t" --json |
      jq '.[0].routes["dispatch.build"] | {completed, failures, p99_ms}'
  done
done
```

This tests whether each service can affect an external request. The
two regressions in the PR depend on a much narrower set of interactions.

## What the study covers

This synthetic burst lasts 300 ms. Six builds arrive in 4 ms. A
disturbance adds 20 ms to template queries admitted in the first 30 ms.
Seven other jobs start between 31 and 62 ms. A dispatch, release and clone
at 200 ms provide clean reference requests. The [objectives](../../examples/forge/invariants.yaml)
allow zero failures per journey.

**How much does timing matter?** Move only the push or install to 240 ms
on both sides and the release succeeds while the clone still fails.
Move only the review, search or migration instead and only the clone
recovers. Shift all seven non-CI arrivals in the burst together in 1 ms
steps from 20 ms earlier to 20 ms later. Both failures appear only at
offsets of −1, 0, +1, +2 and +3 ms in the first Steady comparison.
The three later reference requests stay at 200 ms.

**Why one connection?** Two suffice in the first Steady run but lose
a clone under Random traffic in repetition 7. Check the entire study.

```sh
for v in proposed control two fixed
do
  echo "$v"
  jq '.[0].calibration.runs | {pairs: length,
      regressions: map(select(.new_failures > 0)) | length,
      incomplete: map(select(.insufficient | length > 0)) | length,
      failed: map(select(.failed_requests > 0)) | length}' "$v.json"
done
```

The proposed retry introduces failures in 1,281 of 1,525 comparisons.
The combined fix has no failed external requests in any comparison.
The 61 fitted models repeat the same outcomes across 24 representative
runs and one targeted burst per model. In 366 comparisons, at least one
job gets too little traffic to evaluate its objective. These counts
cannot estimate incident frequency.

The model assumes pinned inputs and safe retries of read-only work.
Response times include required dependencies. Network delays are 1 ms
for HTTP and 0.5 ms for SQL. The simulator models resource use, deadlines
and cancellation. It does not execute Git, verify signatures or evaluate
SQL. Before using the result for a real deployment, check the timing
overlap, client limits and retry safety against that system.
