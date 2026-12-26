# What each actor controls

When `api.get` calls `data.read`, two replicas share responsibility for the
query. The API replica owns the pool that supplied a connection. The
database replica owns the worker running the query. A query can finish and
free its worker while its connection stays open in the client pool. That
is why low worker occupancy does not rule out database connection exhaustion.

Start with [the scene](../manual/scene.md) to choose capacities and [the
scenario](../manual/scenarios.md) to specify traffic. The first table shows the
fields you supply. The second follows the same resources in a replay.

## Scene properties

Each item in `scene.yaml`'s `actors` list names a service or database.
Each replica has its own identity and worker queue.
Each outbound connection policy creates a separate pool, routing state and
resolver state on **every source replica**. The router and resolver are
local to that client. The model does not add a separate proxy service or DNS
fleet.

<table>
<thead><tr><th>Actor or owned component</th><th>Property</th><th>Meaning</th></tr></thead>
<tbody>
<tr><th rowspan="7" scope="rowgroup" align="left" valign="top">Service replica<br><br>One process handling every route of a service. All its routes compete for the same workers.</th><td><code>type</code></td><td>Use <code>service</code> for a process that accepts requests and can make downstream calls.</td></tr>
<tr><td><code>name</code></td><td>Unique name in the scene. The service named <code>api</code> has replicas <code>api-0</code>, <code>api-1</code> and so on.</td></tr>
<tr><td><code>replicas</code></td><td>Number of independent instances created at startup. Defaults to one. A range with <code>min</code> and <code>max</code> describes separate deployments, each with a fixed count.</td></tr>
<tr><td><code>workers</code></td><td>How many requests can run at once on this replica. A request still needs its worker while waiting on a downstream call.</td></tr>
<tr><td><code>queue</code></td><td>Where requests wait when a worker is unavailable. Omit it to reject excess traffic.</td></tr>
<tr><td><code>routes</code></td><td>List of operations the service accepts. For example, the scenario refers to route <code>get</code> on service <code>api</code> as <code>api.get</code>.</td></tr>
<tr><td><code>connections</code></td><td>List of outbound clients. Two routes on this replica calling <code>data</code> share the same pool.</td></tr>
</tbody>
<tbody>
<tr><th rowspan="7" scope="rowgroup" align="left" valign="top">PostgreSQL replica<br><br>One database instance that accepts connections and runs queries.</th><td><code>type</code></td><td>Use <code>postgres</code> to model simple queries against a database with a connection limit.</td></tr>
<tr><td><code>name</code></td><td>Unique name in the scene. A client calling <code>data.read</code> uses the database name <code>data</code> as its connection target.</td></tr>
<tr><td><code>replicas</code></td><td>How many independent instances are available to callers. Supply a count or a range with <code>min</code> and <code>max</code>. Defaults to one. Replication of stored data is outside the model.</td></tr>
<tr><td><code>max_connections</code></td><td>Required per-instance limit on open client sessions, including idle ones. Every client must compete for the same budget.</td></tr>
<tr><td><code>workers</code></td><td>How many queries the instance can execute at once.</td></tr>
<tr><td><code>queue</code></td><td>Where a connected client can wait for a query worker. A discarded query consumes no worker.</td></tr>
<tr><td><code>operations</code></td><td>Query classes such as <code>read</code>. A class defines a cost. The simulator does not execute SQL.</td></tr>
</tbody>
<tbody>
<tr><th rowspan="7" scope="rowgroup" align="left" valign="top">Route or query class</th><td><code>endpoint_name</code></td><td>Local name for a service route, such as <code>get</code>. Each name can occur once per service.</td></tr>
<tr><td><code>operation_name</code></td><td>Local name for a database operation, such as <code>read</code>. Each name can occur once per database.</td></tr>
<tr><td><code>protocol</code></td><td>Every route declares <code>http1</code>. Every PostgreSQL operation declares <code>postgres_simple</code>. Clients must use the matching protocol.</td></tr>
<tr><td><code>latency_ms</code></td><td>Observed response time including dependencies. Supply a constant, percentiles or a histogram. The <a href="../manual/scene.md#measured-response-times">measurement boundary</a> determines which queueing and transit times are included. Use exactly one timing field.</td></tr>
<tr><td><code>local_work_ms</code></td><td>Known local processing time after admission. The simulator can start independent downstream calls while this work runs. A database read that starts at 12 ms and needs 7 ms can finish at 19 ms.</td></tr>
<tr><td><code>response_class</code></td><td>HTTP routes only. When the work completes normally the caller receives a <code>2xx</code> response by default. A <code>3xx</code> also succeeds. A <code>4xx</code> fails without retry. A <code>5xx</code> can trigger a retry.</td></tr>
<tr><td><code>on_disconnect</code></td><td>The default <code>cancel</code> stops queued or running work when cancellation arrives. With <code>continue</code> the receiver can finish, still subject to any forwarded deadline.</td></tr>
</tbody>
<tbody>
<tr><th rowspan="2" scope="rowgroup" align="left" valign="top">Worker queue<br><br>Owned by one service or database replica.</th><td><code>capacity</code></td><td>How many requests can wait in addition to those running.</td></tr>
<tr><td><code>discipline</code></td><td><code>fifo</code> serves the oldest waiter. <code>lifo</code> serves the newest.</td></tr>
</tbody>
<tbody>
<tr><th rowspan="6" scope="rowgroup" align="left" valign="top">Outbound client<br><br>One source replica calling one destination.</th><td><code>target</code></td><td>Destination actor name. Each source service can define one connection policy per destination.</td></tr>
<tr><td><code>protocol</code></td><td>Choose <code>http1</code> for a service or <code>postgres_simple</code> for a database. Both support one in-flight request per session.</td></tr>
<tr><td><code>timeout_ms</code></td><td>Time allowed for one attempt, from the start of pool acquisition. Each retry starts its own timer.</td></tr>
<tr><td><code>network_ms</code></td><td>Time for the outbound request to travel after acquiring a connection. Replies have no independent transit delay.</td></tr>
<tr><td><code>propagate_deadline</code></td><td>Send the attempt deadline to the destination. A service that received a deadline with 25 ms left can grant at most 25 ms even when its own timeout is longer.</td></tr>
<tr><td><code>cancel_ms</code></td><td>How long the destination takes to receive cancellation after the caller gives up. Zero delivers it immediately. A receiver can finish earlier.</td></tr>
</tbody>
<tbody>
<tr><th scope="rowgroup" align="left" valign="top">Load balancer</th><td><code>balance</code></td><td>Choose a destination for a new session. <code>round_robin</code> rotates through eligible replicas. <code>random</code> samples one. <code>least_loaded</code> minimizes busy plus queued work, breaking ties by open connections and then replica index.</td></tr>
</tbody>
<tbody>
<tr><th scope="rowgroup" align="left" valign="top">DNS resolver</th><td><code>dns_ttl_ms</code></td><td>How long to reuse an endpoint list. A stale list can still point to a failed replica. Omit this field for a live list. Existing sessions keep their original destination.</td></tr>
</tbody>
<tbody>
<tr><th rowspan="9" scope="rowgroup" align="left" valign="top">Connection pool<br><br>Reuses sessions and holds callers waiting for capacity.</th><td><code>pool.size</code></td><td>Upper bound on open sessions. With four source replicas each limited to eight sessions, the client can open up to 32 sessions to this destination.</td></tr>
<tr><td><code>pool.queue_capacity</code></td><td>Additional callers allowed to wait for a session. Zero rejects excess calls immediately.</td></tr>
<tr><td><code>pool.discipline</code></td><td>Grant a freed session to the oldest (<code>fifo</code>) or newest (<code>lifo</code>) waiting caller.</td></tr>
<tr><td><code>pool.acquire_timeout_ms</code></td><td>Maximum wait for a lease. Acquisition ends this wait. The attempt timer keeps running.</td></tr>
<tr><td><code>pool.min_size</code></td><td>How many open sessions the pool tries to maintain, including those already busy. Each replica keeps its own minimum even when idle.</td></tr>
<tr><td><code>pool.idle_timeout_ms</code></td><td>How long a returned connection may remain idle before it becomes eligible for eviction. Omit for unlimited idle time.</td></tr>
<tr><td><code>pool.idle_eviction</code></td><td>With <code>excess</code>, retire idle sessions down to the minimum. With <code>all</code>, retire even the last expired session before trying to refill.</td></tr>
<tr><td><code>pool.max_lifetime_ms</code></td><td>Age at which a session retires, measured from its initial open. A busy session finishes the current operation before retirement.</td></tr>
<tr><td><code>pool.reuse</code></td><td>Select the newest idle session with <code>lifo</code> or the oldest with <code>fifo</code>. This choice is independent of the order of waiting callers.</td></tr>
</tbody>
<tbody>
<tr><th rowspan="5" scope="rowgroup" align="left" valign="top">Retry policy<br><br>Controls new attempts for one failed call while its caller remains active.</th><td><code>retry.max_attempts</code></td><td>Total tries, including the first. Three allows two retries.</td></tr>
<tr><td><code>retry.backoff</code></td><td>For retry number k, multiply the initial delay by 1 for <code>fixed</code>, k for <code>linear</code> or 2 to the power k−1 for <code>exponential</code>.</td></tr>
<tr><td><code>retry.initial_delay_ms</code></td><td>Delay before the first retry, before jitter.</td></tr>
<tr><td><code>retry.max_delay_ms</code></td><td>Maximum delay before any one retry.</td></tr>
<tr><td><code>retry.jitter</code></td><td><code>none</code> uses the capped delay. <code>full</code> samples uniformly between zero and that value, inclusive.</td></tr>
</tbody>
</table>

## What a replay shows

In a JSON or YAML replay, look up an instance such as <code>api-0</code> under
<code>snapshot.actors</code>. Read its pool for <code>data</code> alongside
the database's <code>open</code> count. If the pool reports eight idle
connections, those connections still count against the database's limit.

<table>
<thead><tr><th>Owner</th><th>Property</th><th>Meaning at the selected tick</th></tr></thead>
<tbody>
<tr><th rowspan="5" scope="rowgroup" align="left" valign="top">Replica<br><br>One entry per instance under <code>actors</code>.</th><td><code>workers</code></td><td>Current worker capacity, including any temporary reduction.</td></tr>
<tr><td><code>busy</code></td><td>Workers currently occupied. This can temporarily exceed a reduced capacity until existing work finishes.</td></tr>
<tr><td><code>queued</code></td><td>Requests waiting for a worker at this replica.</td></tr>
<tr><td><code>open</code></td><td>Incoming sessions from other replicas. Idle sessions still count.</td></tr>
<tr><td><code>pools</code></td><td>Outbound pools keyed by destination name.</td></tr>
</tbody>
<tbody>
<tr><th rowspan="10" scope="rowgroup" align="left" valign="top">Outbound pool<br><br>One per destination under <code>pools</code>.</th><td><code>busy</code></td><td>Connections currently leased to attempts.</td></tr>
<tr><td><code>idle</code></td><td>Open sessions available for reuse.</td></tr>
<tr><td><code>waiting</code></td><td>Callers that have yet to acquire a connection.</td></tr>
<tr><td><code>peak</code></td><td>Highest number of concurrent leases so far.</td></tr>
<tr><td><code>dns_until_ms</code></td><td>Simulated time when the next lookup must refresh its cached endpoint list.</td></tr>
<tr><td><code>retired</code></td><td>Cumulative sessions retired for idle time or age. Cancelling an operation can discard a session without incrementing this counter.</td></tr>
<tr><td><code>warm_failures</code></td><td>Cumulative failed attempts to restore the minimum. The pool retries on the next tick. These attempts do not count as application requests.</td></tr>
<tr><td><code>idle_by_replica</code></td><td>Where the idle sessions terminate. Each still consumes an incoming connection at its destination.</td></tr>
<tr><td><code>round_robin_cursor</code></td><td>Number of round-robin or random selections made by this pool, including warm opens. The least-loaded policy does not advance this counter.</td></tr>
<tr><td><code>waiting_in_arrival_order</code></td><td>Operation IDs in arrival order, even when the next grant goes to the most recent waiter.</td></tr>
</tbody>
</table>

Use <code>snapshot.requests</code> to relate this occupancy to work still in
progress. Each request carries its route, attempt number, parent and root
IDs, elapsed time, deadline, replica assignment and execution state.
See [the replay fields](../architecture/execution.md#inspecting-a-frame) for outstanding prerequisites, caller timeouts and cancellation delivery.
