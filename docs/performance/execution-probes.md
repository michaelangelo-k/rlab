# When an optimization can change the answer

Use [the reference executor](../architecture/execution.md) for recording
and any behavior outside the [summary model](../architecture/execution-fidelity.md).
The [differential test](../../src/world/fanout.rs) checks full reports on
small stars. Reduce pool capacity until a possible denial forces the
general executor. A separate control verifies that a study reserves enough
work for direct inspection.

The [large measurement](README.md) uses ten million steady requests over
ten seconds, each starting 100 calls. Its independent count is
`10,000,000 × 101 = 1,010,000,000` operations. Matching this count alone
would miss a faulty observation or a different assignment of slow calls.
[Branch correlation tests](../../tests/execution.rs) show why
per-dependency histograms do not determine the parent outcome.

## Simultaneous actions

The [event calendar](../architecture/execution.md#why-group-simultaneous-actions)
groups actions by timestamp. A controlled comparison with a binary heap
of individual actions (time, sequence and index into an arena) produced
matching serialized reports in all six cases. With one child per request
the heap could be faster on Random traffic. With eight simultaneous
children, elapsed times in four alternating runs per pattern favored
grouping on this host.

| Traffic | Grouped frames | Heap |
| --- | ---: | ---: |
| Steady | 98–100 ms | 131–139 ms |
| Random | 139–158 ms | 158–160 ms |

These are single-host observations from release builds on Darwin arm64,
Rust 1.95.0. The comparison called `world::execute` on the
[mixed-protocol test model](../../src/world/execution_tests.rs) with
only the HTTP call, 20,000 requests/s for 2 s, repetition zero, one or
eight copies, 128 caller workers, 1,024 target workers and a pool of
1,024 connections. The [reproducible benchmarks](README.md) measure
the shipped executor. They do not include a heap implementation.

## Key order

RLab models each lookup separately. The [deferred cache design](../engineering/priorities.md)
would need to distinguish workloads with identical key frequencies.
Consider ten replicas, each with an empty cache that holds 100 keys.
Send 1,000 calls round robin, ten for each key. Assume a miss fills the
cache before the next lookup and no entry expires.

With ten consecutive calls per key, every replica sees every key once,
giving 1,000 misses. With ten passes over the keys in the same order,
each key returns to its original replica because 100 is divisible by ten.
Only the first pass misses, giving 100 misses. A single replica gives
100 misses in either order. These counts follow from the assumed cache
policy and routing.
