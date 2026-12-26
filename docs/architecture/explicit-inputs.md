# How rlab compiles the service graph

A receiving operation declares what protocol it accepts. A client
declares how it calls that destination, including the pool and timeout.
A journey describes which operations the client calls for a particular
workload. Keeping those declarations separate allows several routes to
share a connection pool while issuing different sequences of calls.

## A complete input

The API below must authenticate a request, read from a database, and
then ask a second service to write an audit record. The API's connections
describe only the available clients. The `after` clauses in the
scenario establish the order of the three operations.

### scene.yaml

```yaml
actors:
  - type: service
    name: api
    workers: 64
    routes:
      - endpoint_name: get
        protocol: http1
        local_work_ms: 1
    connections:
      - target: auth
        protocol: http1
        timeout_ms: 50
        pool: {size: 32}
      - target: data
        protocol: postgres_simple
        timeout_ms: 50
        pool: {size: 32}
      - target: audit
        protocol: http1
        timeout_ms: 50
        pool: {size: 32}
  - type: service
    name: auth
    workers: 32
    routes:
      - {endpoint_name: check, protocol: http1, local_work_ms: 2}
  - type: service
    name: audit
    workers: 32
    routes:
      - {endpoint_name: write, protocol: http1, local_work_ms: 1}
  - type: postgres
    name: data
    workers: 32
    max_connections: 64
    operations:
      - {operation_name: read, protocol: postgres_simple, local_work_ms: 8}
```

### scenarios.yaml

```yaml
scenarios:
  - name: outage
    duration: 1s
    workload:
      - {journey: api.get, rps: 1000, deadline_ms: 250}
    journeys:
      - entry: api.get
        calls:
          - {target: auth.check, id: check}
          - {target: data.read, id: read, after: [check]}
          - {target: audit.write, after: [read]}
    events:
      - {at: 500ms, duration: 100ms, target: auth, unavailable_replicas: 1}
```

### invariants.yaml

```yaml
invariants:
  - {name: availability, target: api.get, metric: failures, max: 0, window: 1s}
```

The caller references `data.read` in the scenario. The declaration
`operation_name: read` defines that operation on `data`. The client
policy comes from `api.connections` where `target` is `data`. Every
route on an API replica shares this client. Each other API replica
creates an independent copy of the pool.

## Compile once for each selected deployment

```mermaid
sequenceDiagram
    participant A as api::Study
    participant S as input::scene
    participant J as input::scenarios
    participant I as invariant::Rules
    A->>S: Decode resolved scene and assign actor and route IDs
    S->>S: Check each client against its destination
    alt Missing declaration or protocol mismatch
        S-->>A: Input error with field context
    else Valid scene
        S-->>A: Typed actors and routes
        A->>J: Resolve entries, steps, prerequisites and events
        J->>J: Reject cycles in either graph
        J-->>A: Compiled scenarios or input error
        opt Valid scenarios
            A->>I: Resolve objective targets and load base rules
            I-->>A: Rules or input error
        end
    end
```

[Replica selection](../../src/experiment/grid.rs) locates ranges by
actor name and list position. The application resolves each selected
count before [input::parse](../../src/input.rs) builds a model. Each
document may be YAML or JSON. The decoder rejects unknown or duplicate
fields, and the loader rejects conflicting names and missing references.

[The scene compiler](../../src/input/scene.rs) uses the `type` tag
to distinguish service routes from database operations. A service
route requires an `endpoint_name` and an operation requires an
`operation_name`. Both require a protocol, including an entry route
that receives only direct workload traffic. Changing the client's
protocol for `data` to `http1` fails before any traffic runs, even
if the scenario never calls that client.

[The scenario compiler](../../src/input/scenarios.rs) resolves two graphs.
The first connects routes. The second connects steps within one route.
In this example, a call from `auth.check` back to `api.get` would create
a cycle in the first graph. Making `check` depend on `read` would
create a cycle in the second. Rejecting both prevents recursive calls
and prerequisites that can never be satisfied.

Actors receive indices in service name order followed by database name
order. Within a replica the compiler orders operations by local name and
clients by destination. The input order of streams and calls is retained
because it distinguishes random draws. [Graph projection](../../src/presentation.rs)
uses the compiled indices to emit qualified names and declaration types.
The same graph drives both `rlab describe` and recorded inspections.

## Check the result

With the three files above in one directory, run the following commands.

```sh
rlab describe scene.yaml scenarios.yaml --journey api.get --format mermaid
rlab run scene.yaml scenarios.yaml invariants.yaml --validate-only
rlab run scene.yaml scenarios.yaml invariants.yaml --json
```

The client budgets total 150 ms, which fits the 250 ms deadline.
The scenario temporarily removes the only authentication replica.
The 100 requests arriving from tick 500 through tick 599 receive
failures. Neither dependent call can launch for them. The 900 remaining
requests each execute one read and one write. The
[execution model](execution.md) explains why an error at the first
step prevents both later attempts.
