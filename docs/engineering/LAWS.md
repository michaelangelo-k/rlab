# Engineering laws

## RLab’s goal

Before deployment, RLab helps the user find and explain
reliability regressions by comparing reproducible simulations with and
without a change under the same plausible workload. It distinguishes
simulated impact estimates from real-world measurements and highlights
uncertainties that could change the choice of fix.

## Rules for contributors

These rules govern contributors, including agents acting for the maintainer.
Changing, weakening or bypassing one requires explicit maintainer approval.
Agents may propose and review changes but cannot grant the approvals below.

1. Name the protocol at every connection. List implemented semantics and
   omissions. Never silently substitute HTTP or interpret an unknown option.
2. Register each capability under its type. Expose properties only after
   implementing, testing and documenting their behavior. Build common
   mechanisms once and compose them across actors.
3. Each replica owns its decisions, resources and state. Compose its capabilities
   over explicitly shared resources. Actors learn about other actors only through
   modeled interactions. Represent propagation, delay and staleness when they
   affect behavior. Observers may inspect global state without influencing it.
   Keep bookkeeping inside RLab. Justify abstractions with concrete behavior,
   correctness arguments or measurements.
4. Advance all modeled work on virtual time. Preserve repeatable results for
   the same version, inputs and run identity. Specify races and ownership transfers.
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
10. You may correct factual descriptions of current behavior in the
    [capability priorities](priorities.md) without further approval when
    the correction reflects an already approved implementation. Verify it
    against the code and tests.

    Obtain explicit maintainer approval before making any other edit,
    including adding or removing entries, changing ranks or revising
    planned work or acceptance tests. Present the proposed change, its
    rationale, the evidence and a test that would inform the decision.
    Keep unapproved proposals in the review conversation. Approval of a
    feature or PR does not authorize a priority change.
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
12. During the research preview, delete superseded representations, behavior
    and code paths. Retaining compatibility aliases, readers or transitional
    implementations requires a specific maintainer exception.
    Make new inputs required by default. Allow omission only when it has a
    clear meaning in the current model. When a contract changes, update
    callers, generators, examples, fixtures, tests and documentation together.
    Reject obsolete inputs clearly. Same-version replay still follows law 4.
13. Equivalent descriptions of the same infrastructure and workload must
    produce equivalent simulation results. Implementation choices concerning
    storage, indexing, observation and optimization must preserve modeled
    behavior and the conclusions supported by its evidence.
14. Ask only for information the user can reasonably obtain from configuration,
    source code, standard operational measurements or the experiment itself.
    Prefer direct observations. Infer internal behavior and investigate
    uncertainty inside RLab. Never require simulator bookkeeping or reverse
    engineering the system to compensate for an implementation limitation.
15. Use the protocol's terms and the responsible component's familiar terminology
    for its policies. Keep configuration, diagnostics, metrics, interfaces and
    documentation consistent. Specify modeled subsets and departures.
16. Keep application, dataset, scenario and example specifics out of product
    logic, including presentation rules, labels, thresholds and explanations.
    Derive them from inputs, capability definitions and structured evidence.
    Isolate demonstrations and example transformations from product code.
17. Compare corresponding systems under the same external conditions. Preserve
    identity and scope. Distinguish demonstrated failures, estimates, guarantees
    and gaps. Selection, aggregation, calibration or incomplete exploration
    must never conceal consequential differences or strengthen conclusions.
18. Document the system as it works today. Organize each explanation around
    the question it answers. Keep design rationale, assumptions, sources
    and reproducible evidence beside the behavior they explain. Leave the
    history of changes in version control. Update or remove stale text,
    examples, figures and links in the same change as the behavior.

    Include a rendered chart when it makes a relationship, comparison or
    trend easier to understand. Derive it from a stated formula or traceable
    data. Label the axes, units and cases, explain the takeaway in text and
    verify the plotted values and the rendered result.
