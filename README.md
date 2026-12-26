# RLab

RLab is a local simulator for testing changes to distributed systems before
you deploy them. You describe how your services call each other, how much
traffic they receive and which reliability targets they need to meet.

Run the same traffic with and without a change. Compare the results from
the command line or open RLab Studio in your browser to trace a failed
request and inspect each service at the moment it failed.

[Try the CLI](#try-it) · [Run Studio locally](#run-studio-locally) · [Read the manual](docs/README.md)

## What happens when a database slows down?

When a customer chooses seats on a ticketing site, the site records a
temporary hold in a database so nobody else can buy them during checkout.

In this simulation, we slow down the seat databases in four cities for
800 ms. Each operation takes an extra 18 ms. The map shows where work
queues up (amber) and which services report failures (red).

![The service map shows failures in Toronto, New York, Boston and Washington. The timeline shows 32 failed requests in 20 ms.](docs/screenshots/grandstand.png)

**Rewind to the first failure.** At 699 ms, seven operations failed
together. All seven belonged to one customer’s request to hold seats.
The service that saves the hold spent 12 of the request’s 21 ms waiting
for a database connection. **The query never started.**

![The call tree and timeline trace one request from the ticket site to the database. The connection timeout propagates back through six calls.](docs/screenshots/seat-hold.png)

**Inspect the database connections.** Two services use the same database.
Seat Writer saves the holds. Quote Manager looks up prices. Each keeps its
own pool of reusable connections. Slower queries keep them busy longer.

When the request timed out, all 20 connections in Seat Writer’s pool
were busy. Quote Manager still had an idle connection, but only requests
from Quote Manager could use it.

![At 699 ms, the database inspector shows 20 busy connections for Seat Writer and 19 busy connections and one idle connection for Quote Manager.](docs/screenshots/connection-pools.png)

**Compare the two runs.** With the same traffic and reliability checks,
the site went from **zero failed requests to 1,181**. The only change
was the brief database slowdown.

![The comparison shows the only change was the database slowdown. In Toronto, 35 of 126 attempts to save a hold failed.](docs/screenshots/slowdown-comparison.png)

### Run Studio locally

[Run the database slowdown experiment](docs/manual/studio.md#follow-a-seat-hold-in-grandstand)
to explore the same failure yourself. The guide also includes a streaming
example with 1,024,000,000 incoming requests.

For a smaller first run, install the [Studio prerequisites](docs/manual/studio.md#start-locally),
run the following command from the repository root and open the printed
address in your browser.

```sh
make -C ui run
```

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

RLab is a research preview. The examples use synthetic traffic. Results
depend on the measurements and assumptions in your model.

See the [manual](docs/README.md) for supported capabilities, input formats,
recording and replay, and the CLI and API references.

[MIT license](LICENSE)
