# RLab

RLab is a command-line tool for testing how a change affects the
reliability of a distributed system. It checks for configuration errors
and simulates individual requests so you can compare two configurations
under the same load and failure conditions.

## Try it

**Ask your coding agent**

```text
Use https://github.com/michaelangelo-k/rlab to test this change for regressions.
```

**Run it locally** from the repository root with [RLab installed](docs/manual/cli.md#install-the-cli).
This example tests a retry policy under load. Expect exit code 1 because
the simulated system misses its availability target.

```bash
rlab run \
  examples/cascading-failure/scene.yaml \
  examples/cascading-failure/scenarios.yaml \
  examples/cascading-failure/invariants.yaml
```

## Inputs

RLab reads three YAML or JSON files. In this example, a messaging app
looks up members when users open a workspace (`sync.open`) and checks
permissions when they post a message (`messages.post`). Both calls go to
the same directory service. The proposed change raises `max_attempts`
from 1 to 2 for membership lookups.

| File | What it defines | Example input |
| --- | --- | --- |
| [scene.yaml](examples/cascading-failure/scene.yaml) | Services, databases, resource limits and client policies | A 50 ms timeout and up to two attempts per lookup |
| [scenarios.yaml](examples/cascading-failure/scenarios.yaml) | Request paths, traffic and faults | 27,000 requests per second and a two-second directory slowdown |
| [invariants.yaml](examples/cascading-failure/invariants.yaml) | Reliability requirements specific to your system | At least 99.9% of posts must succeed in each one-second window |

## Output

The command above runs the two-attempt policy. These lines from the
report show the failures by route and the first one-second window in
which too many posts failed.

```text
FAIL  rollout  |  135000 requests  |  1061872 operations  |  seed 42
  route                      attempts     failed     p99 (ok)
  directory.can_post            20000       3998          8ms
  directory.members            105005      59657          9ms
  messages.post                 20000       3998          8ms
  sync.open                     75000      29652          9ms
  FAIL  user.messages_post_availability messages.post  [2006ms]
        1919 of 4000 failed, minimum success 99.9% for starts in [1000, 2000)ms
```

An agent can append `--json` or `--yaml` to get a structured report. The
YAML entry for the directory's permission check accounts for all 3,998
failed posts.

```yaml
directory.can_post:
  attempts: 20000
  completed: 20000
  detached: 0
  detached_ms: 0
  failures: 3998
  p99_ms: 8
  reasons:
    queue_full: 3998
```

The client retries a timed-out lookup after 2 ms, but its cancellation
takes 70 ms to reach the directory. Both attempts can occupy workers at
the same time. During the slowdown, all 2,240 workers become busy and
the directory rejects new permission checks (`queue_full`).

In the [run without retries](docs/examples/cascading-failure.md), 30,000
requests to open a workspace failed and all 20,000 posts succeeded.
**Adding one retry recovered 348 workspace loads but caused 3,998 posts
to fail.** The p99 latency for successful posts was 8 ms in both runs.

## Documentation

RLab is a research preview. The example uses synthetic traffic. Results
depend on the measurements and assumptions in your model.

See the [manual](docs/README.md) for supported capabilities, input formats,
recording and replay, and the CLI and API references.

[MIT license](LICENSE)
