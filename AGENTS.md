# Working on rlab

Read [the engineering laws](docs/engineering/LAWS.md) before changing any part of rlab.
Only the maintainer can approve a change or an exception to those laws.
When working in a larger repository, also follow its verification and
delivery instructions.

Trace the proposed change from an input to an observable result. Start by
adding a failing example and a nearby control. Prefer types which exclude
unsupported states. Resolve input references and validate external values
once at the boundary. Run `cargo fmt`, `cargo clippy --locked --all-targets
-- -D warnings` and `cargo test --release --locked`. For scheduling or
checkpoint changes, compare complete reports from recorded frames against
direct replay at the same ticks and repeat the volume run.

Keep project documentation under [docs/](docs/README.md), except the main
README. Maintain these documents in the same change as the code. Update the
manual, examples, [actor fields](docs/reference/actors.md), [capabilities](docs/reference/capabilities.md)
and their registry. Check CLI and API examples against a release build.
For changes affecting execution or storage, update the architecture and
[performance measurements](docs/performance/README.md). Record the host,
workload and command so others can reproduce the measurement.

When behavior changes, revise the [transition definition](docs/formal/specification.md),
[proofs](docs/formal/proofs.md) and [coverage](docs/formal/coverage.md).
Identify the affected rule and exercise an independent prediction with the
real CLI. Include the limits of what the implementation models.
Never edit a test to fit surprising output without first checking the
independent expectation.

Follow [law 9](docs/engineering/LAWS.md) for [technical debt](docs/engineering/TECHDEBT.md).
Propose each addition or scope expansion to the maintainer in chat and wait
for explicit approval of that item before recording it. Document model
boundaries in the manual regardless. Before handoff, check the entire PR
diff for new or expanded entries and identify the approval for each.
Close resolved entries with the results of their removal tests.

Before changing [priorities](docs/engineering/priorities.md), follow law 10.
Present each proposed change with its evidence and control and wait for
explicit approval. Before implementing a capability or changing its semantics,
follow law 11. Document and obtain approval for the design, including state
ownership, input assumptions, information lost, cost and a paired test.
Keep the [capability evidence table](docs/formal/coverage.md#capability-evidence)
in sync with the registry. A new group must resolve to a design, formal
rule and executable control. Update the actual tests for each changed ID.

For optimizations, compare exit status and complete deterministic outputs
against the reference implementation. Include an independent calculation
and cases with identical marginal measurements but different outcomes.
Ask an independent reviewer to construct histories that the optimization
might incorrectly merge. Record the prediction, result and unresolved
assumptions. Block the optimization on any discrepancy.

For a demo, follow the [terminal walkthrough skill](.agents/skills/terminal-walkthrough/SKILL.md).
