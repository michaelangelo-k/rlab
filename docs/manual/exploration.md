# Exploring replica counts

Use the [scenario](scenarios.md) and [checks](invariants.md) with this scene.

```yaml
actors:
  - id: api
    name: api
    replicas: {min: 2, max: 4}
    workers: 32
    queue: { capacity: 64, discipline: fifo }
    routes:
      - {id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}
    connections:
      - target: data
        protocol: postgres_simple
        timeout_ms: 100
        pool:
          size: 32
          queue_capacity: 24
          acquire_timeout_ms: 20
        retry:
          max_attempts: 2
          backoff: fixed
          initial_delay_ms: 5
  - id: data
    name: data
    workers: 128
    max_connections: 160
    queue: { capacity: 16 }
    operations:
      - id: read
        operation_name: read
        protocol: postgres_simple
        latency_ms: {p0: 1, p100: 1}
```

`rlab plan scene.yaml scenarios.yaml invariants.yaml` compiles the model and
reports the three configurations. `rlab run scene.yaml scenarios.yaml invariants.yaml --replicas api=3`
selects one. `rlab explore scene.yaml scenarios.yaml invariants.yaml` runs all three.
Supply an original scene with concrete replica counts via `--baseline-scene`
to compare each point with the same deployment. Without an explicit original,
each point is evaluated on its own.

Use `--vary api.replicas` to choose an axis. The exhaustive strategy requires
the entire product to fit the budget. The boundary strategy visits the corners.
The sampled strategy draws distinct configurations reproducibly. For either
partial strategy an unvisited configuration remains unknown. Inspect
`unexplored` even when every tested configuration passes.

## Read the evidence

For each PostgreSQL server, `plan` reports four deployments under `capacity`.
Pinned replica counts stay fixed throughout.

| Field | Replica counts |
| --- | --- |
| `at_min` | All free counts at their minimum |
| `at_max` | All free counts at their maximum |
| `worst_case` | Largest excess of full pool sizes over session capacity |
| `worst_case_minimums` | Largest excess of warm pool minimums over session capacity |

Each row gives the client counts and pool sizes, the database replica count
and its total `session_limit`. A negative `headroom` means the `pool_ceiling`
exceeds that limit. If `minimum_sessions` alone exceeds it,
`unsatisfiable_minimums` is true. These checks cover all configured pools
even if no query uses them. Actual refusals depend on demand and routing.

Suppose an API and a database can each run one or two replicas. Each
API replica keeps five sessions open. Each database replica accepts ten
sessions and also has a client pool to the same database with minimum one
and maximum eleven. With two API replicas, the database count has opposite
effects on the two checks.

| Database replicas | Session limit | Full demand | Warm minimums |
| --- | ---: | ---: | ---: |
| 1 | 10 | 21, excess 11 | 11, excess 1 |
| 2 | 20 | 32, excess 12 | 12, spare 8 |

Two database replicas give the largest shortfall for full pools. One
database replica leaves a warm connection without a slot. The configuration
finding names the infeasible minimums. The plan retains both calculations.
[The proof](../formal/proofs.md#which-deployments-did-we-actually-test)
explains why checking these endpoints covers the entire allowed range.
