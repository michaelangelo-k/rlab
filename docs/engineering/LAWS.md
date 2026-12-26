# Engineering laws

These rules govern contributors, including agents acting for the maintainer.
Changing, weakening or bypassing one requires explicit maintainer approval.
Agents may propose and review changes but cannot grant the approvals below.

1. Name the protocol at every connection. List implemented semantics and
   omissions. Never silently substitute HTTP or interpret an unknown option.
2. Register each capability under its type. Expose properties only after
   implementing, testing and documenting their behavior. Build common
   mechanisms once and compose them across actors.
3. Give each replica independent state and identity. Keep request bookkeeping
   inside the infrastructure model. Justify a new abstraction with a concrete
   behavior, correctness argument or measurement.
4. Advance all modeled work on virtual time. Preserve repeatable results for
   the same version, inputs and seed. Specify races and ownership transfers.
5. Reject invalid input at the earliest boundary. Prefer closed types, typed
   identifiers, exhaustive matches and constructors that make unsupported
   states impossible. Resolve references once. Explain any repeated checks.
6. Specify the mathematics of each transition and invariant. Check conservation,
   deadline handling and terminal outcomes against independent expectations.
   Make the best practical effort to establish Rust conformance with tests,
   reference models and adversarial review. State what remains unproved.
7. Keep the manual, proofs and coverage synchronized with the implementation.
   Document assumptions and limitations even when the maintainer has not
   accepted them as technical debt. Distinguish theorems, bounded checks,
   observations and assumptions. Never describe simulation output as
   measured production behavior.
8. Preserve the built-in checks. Keep policy choices such as route latency
   objectives in user inputs. Report missing evidence and incomplete runs.
9. Only the maintainer can accept technical debt. Before adding an entry to
   [TECHDEBT.md](TECHDEBT.md) or expanding the scope of an existing one,
   explain each proposed limitation, the evidence for it, how it could
   change a result and the test that would close it. Obtain explicit
   maintainer approval for each item before editing the register. Silence,
   feature approval and general PR approval do not grant that consent.
   Keep pending proposals in the review conversation. When a removal test
   passes, close the corresponding entry with evidence.
10. Obtain explicit approval for each change to [capability priorities](priorities.md)
    before editing the list. This includes additions, removals, changes in
    rank and revisions to existing entries. When evidence warrants an
    update, first present the proposed change, its rationale, the evidence
    and a test that would inform the decision. Keep unapproved proposals
    in the review conversation. Approval of a feature or PR does not
    authorize a priority change.
11. Before implementing any new actor, capability, property, protocol,
    policy or invariant, document its design under [docs/](../README.md)
    and present it for explicit architectural approval. Apply the same
    rule to changes in modeled behavior. One design may cover related
    items if it identifies each one and makes its implementation clear.

    Explain the infrastructure problem and keep application business logic
    outside the simulator. Show an example input and trace it through the
    proposed implementation to an observable result. Specify defaults,
    state ownership, timing, resource use, failure handling and interactions
    with existing behavior. Explain the tradeoffs and how tests will
    distinguish the proposed behavior from today's.

    Wait for explicit approval of the documented implementation details
    for each item. A feature request, a priority ranking or silence cannot
    substitute for design approval. If the implementation would depart from
    the approved design, document the difference and obtain approval before
    proceeding with it.
