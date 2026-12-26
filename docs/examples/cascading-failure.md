# Why would retrying a workspace load stop someone else from posting?

A messaging client opening a workspace loads its membership list. Someone
already online needs a permission check to post a message. The two calls
use different routes on a directory service with four replicas.

```text
+---------------+     +-------------------------+
| sync.open     | --> | directory.members       |
+---------------+     |                         |
                      | 4 x 560 shared workers  |
+---------------+     |                         |      +-------------------+
| messages.post | --> | directory.can_post      | ---> | permissions.check |
+---------------+     +-------------------------+      +-------------------+
```

The complete [API platform](../../examples/cascading-failure) has 105
services and 390 replicas. It receives 27,000 requests per second. Besides
15,000 workspace loads and 4,000 message posts, 13 other journeys also use
the directory for profile lookups. Each replica rejects a call if it has no
available worker. There is no waiting queue.

A rollout slows the directory's local work for two seconds, starting at
1 s. Membership takes 135 ms instead of 9 ms. The permission and profile
routes spend their time waiting on other services and have no local delay.
The [scenario](../../examples/cascading-failure/scenarios.yaml) leaves those
other services at their ordinary speed.

## Compare one attempt with two

Sync waits 50 ms for membership. A second attempt might recover a workspace
load when the slowdown ends. Run both policies from the `rlab` directory.
Both exit 1 because even the original policy misses some workspace loads.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
cd examples/cascading-failure
work=$(mktemp -d)
sed 's/max_attempts: 2/max_attempts: 1/' scene.yaml > "$work/once.yaml"
rlab run "$work/once.yaml" scenarios.yaml invariants.yaml
rlab run scene.yaml scenarios.yaml invariants.yaml --record "$work/retry.rlab"
```

| Five seconds of traffic | One attempt | Up to two attempts |
| --- | ---: | ---: |
| Membership attempts | 75,000 | 105,005 |
| Failed workspace loads out of 75,000 | 30,000 | 29,652 |
| Failed posts out of 20,000 | 0 | 3,998 |
| Failed profile lookups out of 40,000 | 0 | 9,135 |

The extra attempt saves 348 workspace loads. To see when the other requests
fail, count failed posts in half-second intervals. This query uses `jq` to
print the interval start and count for the recorded outcome.

```sh
rlab series "$work/retry.rlab" --metric route.rps --route messages.post \
  --status failed --bucket 500ms --to 5s --json |
  jq '.points[] | {start_ms, count}'
```

Of the 3,998 failures, 3,995 occur during the two-second slowdown. Why
does a slower membership lookup matter to a permission check? When sync
stops waiting at 50 ms, its cancellation takes another 70 ms to arrive.
An admitted membership call can hold a directory worker for 120 ms.
The retry can start at 52 ms, while that first call is still running.

At 15 new loads per millisecond, one attempt can occupy 1,800 workers during
the slowdown. The four replicas have 2,240 workers in total. Overlapping
retries can exhaust that capacity. Look at the directory 110 ms into
the slowdown.

```sh
rlab inspect "$work/retry.rlab" --at 1110ms --json |
  jq '.[0].snapshot | {
    busy: ([.actors | to_entries[] | select(.key | startswith("directory-")) | .value.busy] | add),
    abandoned: ([.requests[] | select(.route == "directory.members" and .caller_done_ms != null)] | length)
  }'
```

All 2,240 workers are occupied. Of these, 1,050 still serve calls that sync
has abandoned. A new post can fail before the permissions service receives
any work. The directory reports `queue_full` on its permission route.

## Isolate the time spent on abandoned calls

Keep the retries and the same slowdown. Deliver cancellation immediately.

```sh
sed 's/cancel_ms: 70/cancel_ms: 0/' scene.yaml > "$work/immediate.yaml"
rlab run "$work/immediate.yaml" scenarios.yaml invariants.yaml
```

The membership timeouts remain and the command still exits 1. This time
all posts succeed. Before enabling retries, test how quickly the receiver
actually releases its workers after the caller times out.

## Where the example comes from

[Slack's February 2022 incident report](https://slack.engineering/slacks-incident-on-2-22-22/)
describes slow client startup, retries and contention affecting people who
were already connected. We use that interaction to test a shared worker
pool. Slack's incident involved a database tier. The directory, worker
counts, cancellation delay and outcomes here are simulated. Google's
[analysis of cascading failures](https://sre.google/sre-book/addressing-cascading-failures/)
covers the underlying deadline and retry tradeoffs.
