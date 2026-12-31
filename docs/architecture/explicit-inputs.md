# Compilation and identity

Compile a [scene](../manual/scene.md), [scenarios](../manual/scenarios.md)
and [invariants](../manual/invariants.md) into one model. The parser rejects
ambiguous types, duplicates, unknown fields and invalid references. Labels
resolve references. Stable IDs identify behavior. Array indices address
the storage of this compilation only. Preserve the mapping to user labels
for diagnostics, graphs, recordings and explanations.

The compiler sorts independently declared entities by stable ID, resolves
prerequisites and drops unreachable steps from execution. Keep declarations
for graph inspection. Adjacent equal effects are continuous. A disabled
call cannot consume a draw or reserve a result. An idle client with a warm
pool still owns real capacity. The executable dependency graph and the
resource graph answer different questions.

One actor may serve HTTP and PostgreSQL on shared workers. A connection is
identified by caller, destination and protocol. A request is identified by
its incoming stream and ordinal, then call, copy and attempt through the
tree.
See the [compiler](../../src/input.rs) and [identity controls](../../src/world/identity_tests.rs).

## Addressing a draw

RLab uses [indexed SplitMix64](../../src/world.rs) to compute draws
from keys and counters. Distinct purposes use separate draws. A retry
in one branch cannot consume a draw reserved for a sibling.
[Salmon et al.](https://thesalmons.org/john/random123/papers/random123sc11.pdf)
describe the general principle of counter-based generation.

A traffic pattern repetition supplies the internal index. A stream's stable
identity and its request ordinal address a root. Even counters address
arrivals and odd counters address changes of rate. Each selected copy and
attempt extends its parent's key using the call ID. The
[transition specification](../formal/specification.md#deterministic-draws)
gives the formulas. The logical request identity used to compare results is
separate. A draw value cannot serve as a unique identity.

Numeric tokens pass through [exact decimal parsing](../../src/input/decimals.rs)
before replica substitution or RPC conversion. The YAML syntax check retains
types and rejects duplicate keys. Revisiting the original tokens keeps a
picosecond after three hours distinguishable from a timeout. The
[transport controls](../../tests/rpc.rs) run this boundary in both encodings.
