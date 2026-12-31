# What crosses a connection

An actor can serve HTTP requests, execute PostgreSQL queries and call other
actors using both protocols. Each replica has a shared worker limit and
worker queue. A client on that replica owns a separate pool, DNS answer,
waiting queue, selection cursor and outstanding request counts for each
destination and protocol. A server enforces its own admission limits.

Declare `protocol` at both ends of a connection. A journey from an HTTP
route to a PostgreSQL operation needs a `postgres_simple` client at the
caller. The destination's `max_connections` counts PostgreSQL sessions
only. A second connection between these actors can use `http1`. Their
pools have independent limits. When a destination serves both protocols,
replay distinguishes its pools with `#http1` and `#postgres_simple`.

| Protocol | Exchange | Outside this model |
| --- | --- | --- |
| `http1` | One request at a time on a reusable HTTP/1.1 connection, with pipelining disabled. | Methods, headers, individual status codes, streaming, body sizes, connection setup and TLS. |
| `postgres_simple` | One simple query at a time. Opening a session consumes one server connection slot. The query then competes for a worker. | SQL semantics, transaction state, authentication, locks, reserved slots, pooling proxies and wire messages. |

The supported subsets are explicit. Unsupported protocols fail compilation.
No network connection leaves the simulator. The configured `network_ms`
models transit to the receiver. An answer becomes visible to the caller
at receiver completion. There is no separate reply delay.

## What an HTTP caller receives

A route sends its configured `response_class` after processing and all
required calls succeed. The default `2xx` and an explicit `3xx` complete
the call. RLab does not follow redirects. A `4xx` ends this call without
retry. A `5xx` permits a retry when the client policy allows one. If the
attempt has already timed out, a later reply cannot change its outcome.

This is a policy for one hop. A dependency's `4xx` stops a gateway from
retrying that call. The gateway reports a downstream failure to its own
caller. That caller may retry the gateway request. External traffic sends
each generated request once. RLab applies configured retries without
inferring application idempotency. Actual HTTP clients have to consider
whether an operation can safely be repeated.
[RFC 9110 §9.2.2](https://www.rfc-editor.org/rfc/rfc9110.html#section-9.2.2)

## Following a new session

1. A call becomes eligible. Its timeout starts before it asks the client's
   pool for a permit. If all permits are leased, a request waits up to the
   acquisition timeout or fails immediately if the queue is full.
2. With `round_robin` and `random`, reuse a pinned idle session when
   possible. The default reuse policy takes the most recently returned
   session. `reuse: fifo` takes the oldest. Otherwise select a new address
   from the local DNS answer, refreshing it at expiry. The setting
   `dns_ttl_ms` also applies to an empty answer. Without a TTL, each lookup
   sees the current available set.
3. With `least_outstanding_requests`, choose among endpoints with usable
   idle sessions and, when there is room to open another connection, the
   DNS answer. Minimize the number of dispatched requests this client is
   still waiting for at the endpoint. Break ties using the logical request
   and local replica index. Reuse an idle session at the selected address
   if possible. Warm opens may use only the DNS answer.
4. The destination may reject a new connection because the chosen replica
   is unavailable or its PostgreSQL connection limit is full. A refusal
   creates no session. On dispatch over either a new or a reused session,
   increment that endpoint's outstanding count **before transit**.
5. The receiver checks availability on delivery, then admits the operation
   to a worker, queues it or rejects it. Already admitted or queued work
   can drain through an outage. A session that reaches an unavailable
   endpoint closes. A full worker queue can return a reusable session.
6. On reply, timeout or abandonment, decrement the outstanding count once.
   Neither a late response nor a stale timer can decrement it again.
   An idle connection contributes zero. The server's worker count and
   the client's count of leases are separate quantities.

For example, one client dispatching 15 calls over three fresh endpoints
with no replies yet and room for 15 connections assigns five to each.
A second client may see three idle endpoints at the very same time. Neither
learns the other's choices or the server's queue length.

## When a caller stops waiting

The [cancellation example](../../tests/fixtures/cancel/scene.yaml) has a
caller waiting 100 ms for a suggestion. In the first Steady run, its first
call starts at 0 ms. Search times out at 100 ms and closes the HTTP
connection. With `cancel_ms: 100`, the catalog worker continues until
200 ms. If it had finished at 150 ms it would release the worker then.
A retry can therefore overlap an earlier attempt's server work.

| At abandonment | HTTP/1.1 client | PostgreSQL client |
| --- | --- | --- |
| Still waiting for a lease | Remove the waiter. | Remove the waiter. |
| In transit | Discard delivery, close connection, release lease. | Discard delivery, close session, release lease. |
| Queued or running at receiver | Close the connection and release its lease immediately. | Keep the lease until completion or cancellation. A normal late result drains the session and can permit reuse. Effective cancellation retires the session. |

A persistent HTTP connection requires consuming the entire response before
reuse. Closing on abandonment is RLab's client policy.
[RFC 9112 §9.3](https://www.rfc-editor.org/rfc/rfc9112.html#section-9.3)

A PostgreSQL client waits for the response even after requesting cancellation.
The model treats a completed query as reaching `ReadyForQuery`. It models
cancellation delivery delay and the race with a normal reply. It omits the
extra connection for a `CancelRequest` and conservatively closes the session
after effective cancellation. A stale cancellation cannot interrupt a
subsequent query in this model.
[PostgreSQL 18 message flow §§54.2.2 and 54.2.8](https://www.postgresql.org/docs/18/protocol-flow.html)

A queued or running receiver with `on_disconnect: cancel` stops when the
cancellation arrives, unless it finishes first. With `continue` it can
keep processing, including downstream calls. A propagated deadline sets an
independent stop even in `continue` mode. Each hop with
`propagate_deadline: true` forwards the earlier of its own expiry and the
expiry it received. These fields describe application policy. The modeled
wire protocols do not automatically transmit the caller's timeout. For
external traffic the entry route sees the timeout unless set to `continue`.

## When a connection stops occupying capacity

Maximum lifetime starts at open. An in-use session can finish its current
operation and retires on return if it has reached that lifetime. Idle time
starts at the most recent return. With `idle_eviction: excess`, the pool
protects its minimum open count from idle retirement. A maximum lifetime
takes precedence over this floor. A previously protected, already idle
session exposed by growth becomes eligible for retirement at the next
representable instant.

On a maintenance event, all due pools retire expired idle sessions before
any opens. Clients try to restore their minimums in stable actor, replica
and connection order. An unsuccessful warm open stops that pool's refill.
A shortfall after settlement schedules a retry one millisecond later.
A checkpoint, another actor's traffic or finer chart buckets cannot advance
that retry. Opening and closing are instantaneous. RLab does not model
connection setup costs or a background client's adaptive retry policy.
