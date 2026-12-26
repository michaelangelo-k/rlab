# What crosses a connection

The protocol determines which endpoint the client can reach and what one
open session represents. Once a client acquires a permit it holds that
permit until the receiver releases the work or delivery fails. This
can outlast the caller's timeout. Persistent sessions make a second
request behave differently from the first. Opening a session selects a
replica, while reusing one keeps its existing destination.

Set `protocol` on each receiving route or operation and on each outbound
connection in the [scene](../manual/scene.md). If a service accepts
`http1` on `api.get` and calls `data.read`, the connection to `data` and
the database operation `read` must both declare `postgres_simple`.
rlab checks the connection even if the scenario never calls `data`.
Direct workload traffic uses the receiving route's protocol.

| `protocol` | Receiver and modeled exchange | Outside this model |
| --- | --- | --- |
| `http1` | A service route receives one request at a time on a reusable HTTP/1.1 connection. Pipelining is disabled. A service can open several connections. | Headers, methods, individual status codes, body sizes, streaming and TLS. |
| `postgres_simple` | One simple query at a time on a session to a database operation. The database first admits the connection against `max_connections`. Its worker queue then controls query admission. A session can survive many queries. | SQL execution, transaction state, authentication, locks, reserved slots, pooling proxies and wire messages. |

These are reliability models of subsets of [HTTP/1.1](https://www.rfc-editor.org/rfc/rfc9112.html#name-persistence)
and [PostgreSQL simple query flow](https://www.postgresql.org/docs/current/protocol-flow.html#PROTOCOL-FLOW-SIMPLE-QUERY).
No packets leave the process. The model rejects protocol names outside the
table, including HTTP/2, HTTP/3 and gRPC. A multiplexed stream requires a
different capacity model.

## What an HTTP caller receives

A route's `response_class` is the response it sends when its local work
and all required downstream calls succeed. The default `2xx` and an
explicit `3xx` both complete the call. The simulator does not follow a
redirect. A `4xx` ends this call without a retry. A `5xx` lets the direct
caller try again if its policy permits. That distinction matters when a
gateway makes three attempts and its own client has a shorter deadline.
An earlier timeout still counts as a timeout even if the server would
have returned a `2xx`.

The class belongs to one hop. For example, a dependency's `4xx` stops
the gateway retrying that dependency. The gateway reports a downstream
failure to its own caller. A retry policy on that outer connection can
still launch a new gateway request. Consult the [metric reference](metrics.md)
for how individual attempts contribute to rates.

## Following a new session

1. A route becomes eligible to call a destination. Its client replica asks
   the corresponding pool for one permit. The attempt deadline is already running.
2. The pool reuses an idle session when possible. The default is the
   most recently returned session. Set `reuse: fifo` to take the oldest idle one.
   Otherwise the client uses the current endpoint set or its local DNS answer.
   A configured `dns_ttl_ms` caches the set, including an empty answer. At or
   after expiration the next open refreshes the answer. This is DNS behavior
   for discovery, not another value for the connection's protocol.
3. For a new session the client uses its own round-robin cursor, a seeded
   random index or the least-loaded endpoint. The latter minimizes busy plus
   queued work, then open connections, then replica number. A stale selection
   can be unavailable. The attempt fails and the retry policy decides what follows.
4. Database session capacity is checked on opening. A successful open consumes
   a session even before delivery. The configured network delay is outbound.
   The receiver checks availability again on delivery. There is no separate
   return latency. Existing admitted and queued work can drain during an outage.
5. Completion returns a reusable session to its owning pool. An unavailable
   endpoint or an abandoned attempt closes the session on release. A
   refusal to open creates no session. Other failures, such as a full
   worker queue, return the session unless it has reached its maximum age.

## When a caller stops waiting

In the [catalog example](../../tests/fixtures/cancel/scene.yaml), search
waits 100 ms for a suggestion. The first call starts at 0 ms. At 100 ms
search receives a timeout and can fail or retry. At that instant the
catalog is still processing the call. With `cancel_ms: 100`, the catalog
releases its worker at 200 ms. If it finished at 150 ms it would release
the worker then. Either way the late completion cannot change the
timeout that search already received.

For both protocols, rlab applies the delay only after the request reaches
the receiver's queue or a worker. Before delivery it removes the local
waiter or discards the in-flight delivery immediately. A receiver using
`on_disconnect: continue` ignores the cancellation signal. It can start
more work, including retries, while it finishes. Its caller's pool keeps
the lease until the receiver stops and then discards the session. A retry
that starts earlier needs another permit. This is a conservative ownership
assumption. Some clients can replace a socket while server work continues.

An explicit deadline can stop work before cancellation arrives. If search
sets `propagate_deadline: true`, the catalog knows the 100 ms deadline
and enforces it even in `continue` mode. Each hop can forward only the
deadline it received or its own shorter timeout. If search keeps its
timeout private, the catalog can send its own timeout to a database,
but it cannot forward the 100 ms value. For external traffic the entry
route sees the client deadline unless it uses `continue`. In that case
the timer belongs only to the client.

## When a connection stops occupying capacity

At the start of each frame, after processing timeouts, all pools retire
expired idle sessions. The maximum lifetime runs from the original open,
even across many queries. An in-use session that reaches that age can
finish the current operation. The idle timeout runs from the most recent
return. With `idle_eviction: excess`, the pool stops retiring idle sessions
once its total open count reaches `min_size`. Maximum lifetime takes
precedence over that floor.

After all retirements, clients try to restore their minimums in replica
and destination order. They use the normal discovery, balancing and
capacity checks. A failed open ends that pool's refill for this tick.
A session closed later in the tick can leave a shortfall until the next
refill. Opening and closing are instantaneous. The model omits handshake
cost, background retry backoff and wire-level cancellation messages.
