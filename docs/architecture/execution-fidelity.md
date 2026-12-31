# Exact summary execution

[The optimizer](../../src/world/fanout.rs) recognizes a single ingress
that calls independent HTTP leaves. Scheduling, timing and accounting
use the same frozen fit as the general engine. Multiple replicas, retries,
transport delay, queueing policies, events and window objectives can
disqualify the shortcut. During execution, a possible resource threshold,
timeout or unsupported schedule discards private partial results and
restarts on the general engine.

For simultaneous dispatch with hold times h₀ through hₙ, the parent holds
for H = max(h₀, …, hₙ). Total operation time for that request is H plus
the sum of the leaf holds. A calendar of releases gives the live count.
When every hold is identical, one entry carries all n+1 releases. Otherwise
each branch keeps its own draw. Never combine unrelated leaf histograms.
Aligning two ten-request slowdowns loses ten parents. Separating them can
lose twenty. See [the control](../../tests/execution.rs).

The reference engine produces recordings. The recorded report is compared
against the summary before publication. In unit tests both executors process
the same generated cases and compare every serialized report field.
The [performance guide](../performance/README.md) describes the benchmark.

## Cache behavior

RLab makes a separate request for each modeled lookup. There is no response
cache in either executor. Connection reuse preserves a session, while the
request still runs. See the [key order calculation](../performance/execution-probes.md#key-order)
for an example of behavior a cache would have to preserve.
