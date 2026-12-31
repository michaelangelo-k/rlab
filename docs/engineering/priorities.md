# Which missing capabilities could change the result?

Use this list to decide what to build next. The [capability inventory](../reference/capabilities.md)
lists what actually works today. Revisit this ranking when an experiment
exposes another gap. Record the decision at risk, the smallest control that
distinguishes the explanations, and the observation that would settle it.
Move an item to the inventory only once it has semantics, tests and docs.

The [delivery example](../examples/dinner-rush.md) models each lookup
as a separate request. RLab does not simulate the cache hits in the
[key order calculation](../performance/execution-probes.md#key-order).
Response caching is deferred. The calculation provides a control for that design.

## What happens if the home page needs nine restaurants?

Once the ranking and ad requests finish, `shelf.nearby` asks `cards.build`
for a card for each restaurant. Each card includes a price, an offer and a
delivery estimate. There are two separate decisions here.

**How many calls cross the network?** In [the scenario](../../examples/dinner-rush/scenarios.yaml),
`count: 9` starts nine separate calls. At peak load, 2,000 pages per second
offer 18,000 card calls per second if every page reaches this step.
Sending three restaurant IDs per call would reduce that to 6,000 calls.
Sending all nine together would reduce it to 2,000. All three designs
still need nine cards per page. A batch might take longer to process
and might still cause nine separate maps lookups. Measure both sides
of the service before predicting how much work batching saves.

Here all nine IDs are available together. A service that groups requests
arriving at different times can also wait for more items before sending
a batch. That wait consumes part of the caller's deadline.

**What can the caller return?** Suppose eight cards arrive on time and
the ninth times out after any retries. Today the shelf request fails
and so does the home page. Another service might return eight cards.
That choice is independent of batch size. A single batch can carry
eight successes and one error if the service supports per-item results.
Expiring a cache entry only triggers a fresh lookup on demand. The
failure in this example is missing the response deadline.

Coalescing answers a different question.
If two cards need the *same* estimate on the same replica while it is
being fetched, they can wait for one maps call. Batching can put
*different* requests in the same message.

## Implementation order

| Rank | Capability and owner | What rlab needs to distinguish | First acceptance test |
| ---: | --- | --- | --- |
| 1 | Batching and partial results | How does [grouping nine cards](#what-happens-if-the-home-page-needs-nine-restaurants) affect load? Can the page return eight if one is late? | Compare calls and worker time at batch sizes 1, 3 and 9. Then delay one card beyond its deadline and compare the two response policies at each size. |
| 2 | Admission policy at a gateway or proxy | The example uses a service with one FIFO per replica. Separate active limits, pending limits, per-route reservations, rate limits, priority and retry budgets. | Give navigation reserved capacity under the same burst. Show which route gets rejected, which waits and whether unused slots can be borrowed. |
| 3 | HTTP/2 transport and unary gRPC | Today's HTTP/1 pool allows one active call per connection. Model stream limits per connection, draining, reset scope and connection failure. Layer gRPC deadlines, status and cancellation on top. | Two calls share one connection. Reset one stream and preserve the other. Lose the connection and account for both. Propagate only the remaining deadline. |
| 4 | Network paths and transmission delays | RLab models picosecond timing, several forms of response-time correlation and outbound transit. Model shared network paths, return traffic and payload-dependent transmission costs. | Hold application response times fixed. Vary payload sizes, link capacity and competing traffic. Compare independent and shared network paths. Verify that congestion in either direction can cause timeouts. |
| 5 | Shared runtime resources and database contention | The speed slowdown is supplied. rlab cannot infer it from a CPU quota, disk queue, lock or transaction. Model resource demand separately from elapsed latency. | Hold demand fixed and introduce a competing query. Predict where the queue forms. Compare against host utilization, wait events and a held-out load test. |
| 6 | Service discovery, load balancers and deployment controllers | The scene has DNS caching, session affinity and fixed counts per run. A fifth proxy may take time to become ready or may receive little traffic on long-lived sessions. | Start with four replicas, warm a fifth and drain one old endpoint. Track the first call the new replica serves and the time until pressure falls. |
| 7 | Broker and consumer group actors, then Kafka semantics | Following orders after checkout needs partitions, consumer ownership, lag, acknowledgement, redelivery and rebalance pauses. A worker queue cannot represent those. | Concentrate traffic on one partition. Show rising lag while other consumers are idle. Reassign it and account for outstanding records. |
| 8 | Further protocols chosen from deployment evidence | Model Redis request pipelining, PostgreSQL extended queries or HTTP/3 once a real journey depends on their behavior. A cache policy can exist without assuming a Redis transport. | Identify a failure the current protocols cannot express and reproduce it with a real client and a small control before registering support. |

If a target deployment uses gRPC or reserves capacity by caller, start
with its actual transport and admission rules before making capacity
claims. The ranking above prioritizes what we learned from this example.

For protocol and proxy behavior, see [HTTP/2 stream concurrency](https://www.rfc-editor.org/rfc/rfc9113.html#section-5.1.2),
[gRPC over HTTP/2](https://github.com/grpc/grpc/blob/master/doc/PROTOCOL-HTTP2.md),
[gRPC deadlines](https://grpc.io/docs/guides/deadlines/) and
[Envoy's upstream limits](https://www.envoyproxy.io/docs/envoy/latest/intro/arch_overview/upstream/circuit_breaking).

## Deferred until the basic execution model is verified

When [reducing the state kept for a cache](../architecture/execution-fidelity.md#cache-behavior),
preserve the following behaviors before using the reduced model to
answer questions that depend on them. This is one group of follow-up
experiments. The ranks above stay unchanged. They require a new approved design before implementation.

| Behavior | What a shortcut could miss | Comparison to run |
| --- | --- | --- |
| Nonuniform popularity | A small set of keys receives most of the traffic. | Hold request count and key count fixed, change the hot set's traffic share and compare origin calls. |
| Warm caches | Starting empty can manufacture a startup spike. | Compare an empty replica with one prefilled by the preceding workload. Check first-second misses. |
| Eviction | A capacity limit can remove a key before its expiry. | Cycle through a working set just below and just above capacity and check the next lookup. |
| Expiration | Simultaneous expiry can cause a second burst long after startup. | Align expiry times, then spread them and compare the peak origin queue. |
| Routing affinity | Replicas can see entirely different reuse patterns. | Keep global key frequencies fixed, change key placement and reproduce the [tenfold difference in misses](../performance/execution-probes.md#key-order). |
| Invalidation | A late completion can restore an invalid entry. | Flush during a fetch and check whether the next request can use the earlier result. |
| Outstanding fetches | Many concurrent misses can share one origin call. | Overlap identical reads, time out one follower and count origin attempts and remaining waiters. |

## What would make us change the order?

Capture live calls per page, batch sizes, miss timing by key and replica,
actual proxy admission rules and caller deadlines. If many estimates
share a cross-replica cache, move distributed caching and its transport
ahead of local policy refinements. If most requests are batched,
model the flush delay, batch size and partial failures first. Test
against a separate rush period, including the first affected caller
and the times at which queues recover.

## Non-uniform arrivals within a traffic window

Keep this capability unranked until its position is agreed. RLab already
varies arrival times within a window. At a fixed rate, Steady spaces
requests evenly, Random varies the gaps between requests and Bursty
clusters requests into shorter intervals.

A service receiving 1,000 requests evenly over a second may have no
queue while the same 1,000 requests in the first 10 ms can exhaust
its workers and connection pool.
Compare both schedules with equal offered volume and identical service
times. Check queue depth, pool pressure and deadline failures against
measured arrivals in short time buckets. Varying the rate between
windows alone cannot reproduce a burst within a window.
