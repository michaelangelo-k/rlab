# Actor fields

The [scene manual](../manual/scene.md) is the field reference for
`actors`, `routes`, `operations`, `connections`, `queue`, `pool` and
`retry`. [Protocol behavior](protocols.md) describes the client and
receiver lifetimes. See [capabilities](capabilities.md) for registry names.

| Owner | State |
| --- | --- |
| Replica | Worker capacity, busy workers, admission queue, active disturbance |
| HTTP receiver | Accepted endpoints, response class, disconnect policy |
| PostgreSQL receiver | Open session limit and readiness of each session |
| Outbound client | Pool, waiters, eligible addresses, idle connections, outstanding requests by endpoint, routing cursor |
| Parent request | Remaining prerequisites and copies, attempt timer and retry policy |
| External client | Optional timeout and terminal outcome |

A session may remain open when the request count is zero. A receiver may
still hold a worker after its caller stops waiting. A lease belongs to its
protocol until the modeled release transition.
