# Which deployments can share this database?

In the [Black Friday example](../examples/black-friday.md), the search service
and checkout both read from a catalog database. Search keeps 20 sessions open
per replica, even during quiet periods. Checkout needs a session for each price
quote. Increasing search capacity can therefore reduce checkout capacity.
You can test the whole range of proposed search deployments against the same
traffic.

Build the binary and put it on your PATH as shown in the [manual](../README.md).
Start in `rlab/examples/black-friday`.

## Inspect the connections first

```sh
rlab describe scene.yaml scenarios.yaml --service catalog --include-pools
rlab describe scene.yaml scenarios.yaml --journey buy --format mermaid
rlab describe scene.yaml scenarios.yaml --replicas search=12 --expand-replicas --yaml
```

The first command shows the direct clients of the catalog. The second follows
the calls made by checkout, starting at the route that the scenario calls
`buy`. Reading both views matters. The checkout journey never calls search,
so a diagram of that journey alone omits the competing client.

`describe` compiles the scene and scenarios without running them. It accepts
`--scenario NAME` and the following projections.

| Option | Selection |
| --- | --- |
| `--journey NAME` | Follow outgoing calls from an alias such as `buy` or a qualified journey route such as `checkout.quote`. A shared route appears once per scenario. The graph includes conditional calls even if none fire during a run. |
| `--service NAME` | Show a service or database and its incoming and outgoing connections. Combined with `--journey`, keep only the connections touching that component in the selected journey. |
| `--include-pools` | Include the per-client-replica connection pool minimum, maximum, queue capacity and acquisition timeout in structured data. |
| `--expand-replicas` | List instance names such as `search-0` under the component. Select a count for each visible variable range first. A group connection describes possible routing. It does not assert that every replica contacted every destination. |
| `--format ascii` or `--format mermaid` | Render the graph as text or Mermaid source. Arrows point from caller to dependency. A configured connection without a call in the selected scenarios has a distinct label or dotted arrow. |
| `--json` or `--yaml` | Return the graph document. A frontend can lay out the document directly. |

The graph document contains `scenarios`, `journey`, `service`,
`workload`, `nodes` and `edges`. Workload rows give the scenario, entry
route, start and end ticks, minimum and maximum configured RPS, and deadline.
Each node has a stable `id`, a `kind`, its replica count or range, workers
per replica and a per-replica database limit where applicable. Expanded
nodes add `instances`. Use `routes` for qualified names such as `api.get`
and `data.read`. Use `declarations` for the protocol and local name, even
when the route only receives external traffic. For example, the `api`
node declares `{endpoint_name: get, protocol: http1}` and the `data` node
declares `{operation_name: read, protocol: postgres_simple}`.

Each edge joins a source and target ID and
carries the protocol, timeout, maximum attempts, balancing algorithm and
optional `pool`. Its `calls` list names the issuing and receiving routes and
the scenario. Within each issuing route the zero-based `step` identifies
the call declaration. `after_steps` references prerequisite declarations.
`count` gives the number of copies and `probability_ppm` the chance of sending each one.
Only the full topology includes configured links with an empty `calls` list.

## Choose a deployment

The [scene](scene.md) can assign a fixed number of replicas or a closed
integer range to any service or database. For example, the search service
declares the following field.

```yaml
replicas: {min: 8, max: 18}
```

Both endpoints are required. The bounds satisfy
`1 <= min <= max <= 100000`. The usual aggregate [scene limits](scene.md)
still apply. Omitting `replicas` means one replica. A range with equal
endpoints has only one possible count. Every count stays fixed for the
duration of a simulation. There is no scaling policy.

Use `--replicas search=12` to choose a count in a declared range. Repeat the
option for other ranges. A single run or replay requires an explicit selection
for every variable range.

```sh
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=12
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=18
```

## Plan first, then execute

```sh
rlab plan scene.yaml scenarios.yaml invariants.yaml --vary search.replicas
rlab explore scene.yaml scenarios.yaml invariants.yaml --vary search.replicas
rlab explore scene.yaml scenarios.yaml invariants.yaml --strategy sampled --budget 4 --seed 19 --json
```

`plan` checks the grid and reports its size and database capacity bounds.
Its `worst_case_configuration` lists the static checks for each selected
scenario with the largest allowed client fleets sharing the smallest
allowed database fleets. Use `--scenario NAME` to select one scenario.
A successful plan query returns exit code 0 even if that combination
violates a check. Use `run --validate-only` to gate a specific deployment without
simulation, or `explore` to execute the selected configurations.

With no `--vary`, every unpinned range varies in
lexical name order. To specify axis order, repeat `--vary NAME.replicas`.
Every remaining range must then be pinned with `--replicas NAME=N`. A
fixed scene describes a single configuration.

| Strategy | Configurations selected |
| --- | --- |
| `exhaustive` (default) | Every integer combination. The last axis varies fastest. |
| `boundary` | Every combination of endpoints. Equal endpoints contribute one choice. Interior failures can escape this search. |
| `sampled` | Up to `--budget` distinct configurations. `--seed` defaults to 0 and controls selection alone. Scenario seeds continue to govern the workload. |

The default budget is 1,000 configurations. Choose a value from 1 through
10,000. An exhaustive or boundary plan that exceeds this limit reports
`ready: false`. Execution rejects that plan before running any point. A
sampled plan selects at most the budget. The configuration count must fit
in an unsigned 64-bit integer, even for sampling. Pin additional ranges if
the product overflows. Exploration also bounds the combined serialized
configuration rows at 64 MiB. Choose a smaller sweep if you hit this limit.

For two varying components, the ordinary terminal output shows a matrix
when the selected counts fit within 12 columns and 80 rows. The first
axis runs across the columns. Missing counts can fall between displayed
labels. Larger grids use a table. Structured output always includes
the exact values of both coordinates for each executed row.

## Read the evidence

The catalog accepts 400 sessions. Checkout has four replicas with room
for 34 connections each. Each search replica keeps 20 sessions open and
can open two more. At twelve search replicas, the total pool ceiling
is 4 × 34 + 12 × 22 = 400. Validation flags every deployment above twelve.

The three-second peak in this workload needs fewer sessions. At 6,000
checkout quotes per second and 20 ms per quote, checkout uses 120
sessions. Search stays within its warm pools. The database reaches its
95% utilization threshold at thirteen search replicas. The first refused
quote comes at fifteen, when only 100 sessions remain for checkout.

| Search replicas | Configured ceiling | Peak open sessions | Refused quotes |
| --- | ---: | ---: | ---: |
| 12 | 400 | 360 | 0 |
| 13 | 422 | 380 | 0 |
| 14 | 444 | 400 | 0 |
| 15 | 466 | 400 | 3,000 |
| 18 | 532 | 400 | 12,000 |

`plan` and `explore` use `capacity`. A `run --validate-only` result uses
`configuration.database_capacity` and each `run` report uses
`database_capacity`. Each map is keyed by database. If client service i
has nᵢ replicas,
each with a minimum mᵢ and ceiling pᵢ, and the database has d replicas
with L sessions each, rlab calculates the following bounds across every
configured connection, including idle clients.

| Field | Formula or meaning |
| --- | --- |
| `clients` | Each client name maps to its replica count (`replicas`), per-replica minimum (`min_size`) and pool ceiling (`size`). |
| `replicas` | The number of database replicas d. |
| `minimum_sessions` | Σ nᵢ mᵢ |
| `pool_ceiling` | Σ nᵢ pᵢ |
| `session_limit` | d L |
| `headroom` | `session_limit` minus `pool_ceiling`. Zero means an exact fit. Negative values give the shortfall if every pool fills. |
| `per_replica_limit` | L |
| `unsatisfiable_minimums` | The combined minimum exceeds d L. At least one pool cannot maintain its target. |
| `configured_overcommit` | The ceiling exceeds d L. The pools could request more sessions than the database can supply. The configuration check fails even if the workload uses fewer sessions. |
| `single_replica_overcommit_possible` | The combined ceiling exceeds L. This conservative comparison assumes traffic could concentrate on one destination. It makes no prediction about actual routing. |
| `refusals` | Database attempts rejected for `connection_limit` across the executed scenarios at this point. Only available with simulation evidence. This excludes failed attempts to warm idle pools. |

The plan shows all counts at their minimums (`at_min`), all at their
maximums (`at_max`), and the largest client populations sharing the smallest
database fleet (`worst_case`). Those last bounds are exact for the arithmetic
because increasing a client count cannot shrink either sum and increasing
the database count cannot reduce its aggregate limit. A real request
can still fail for other reasons, including uneven routing, a queue limit
or an expired deadline. The placement flag alone does not fail a
configuration. Use the per-replica peaks and refusal counts to check
where a run actually sent traffic.

`explore --json` and `explore --yaml` add `configurations` to the plan.
Each row has an `index`, the chosen `replicas`, capacity arithmetic,
a `status` and the ordinary scenario `reports` or an execution `error`.
Inspect the route metrics and violations in those reports to understand
what failed. The top-level `passed`, `failed` and `incomplete` counts apply
to attempted configurations. `unexplored` counts points outside the selected
subset. `coverage_percent` is the attempted fraction of the full grid.
Use the exact counts when rounding matters.

A static or runtime violation in an executed row yields status `failed`
(exit 1). A projected worst case outside the sample stays in the plan.
Without a violation, missing evidence or untested configurations yield
`incomplete` (exit 3). A complete grid in which every configured check
passes yields `passed` (exit 0). Invalid input and aborted execution
return exit 2. Passing checks establish only what those checks measure.
An application-specific availability objective belongs in
[invariants.yaml](invariants.md).

## How coverage is checked

For axes with widths w₁ … wₖ the grid contains their product N points.
Repeated division of an integer from 0 to N − 1 by the widths, starting
at the last axis, gives a unique tuple of remainders. Each remainder
selects a replica count by offset from the minimum. The inverse operation
multiplies by the next width and adds the next remainder. These two
operations are inverses, so the enumeration visits each tuple once.
Boundary mode uses the same argument with one or two choices per axis.

Sampling uses Floyd's subset algorithm. At step j, draw a rank between
0 and j inclusive. If that rank was already selected, insert j, which
was unavailable at every earlier step. Each step adds exactly one new
point. Sorted rank order makes the execution order reproducible.
The [grid tests](../../src/experiment/grid.rs) compare small products
against independent nested loops and check sample counts up to a
64-bit population. The [CLI tests](../../tests/exploration.rs) compare
individual sweep reports with direct runs and exercise mixed bounds,
budget rejection, graph filters and incomplete coverage.
