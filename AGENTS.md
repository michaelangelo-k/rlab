# Working on rlab

Read [the engineering laws](docs/engineering/LAWS.md) before answering
RLab questions, proposing designs, reviewing work or making changes.
During the research preview, delete superseded behavior (law 12).
Only the maintainer can approve a change or an exception to those laws.
When working in a larger repository, also follow its verification and
delivery instructions.

Trace the proposed change from an input to an observable result. Start by
adding a failing example and a nearby control. Prefer types which exclude
unsupported states. Resolve input references and validate external values
once at the boundary. Run `cargo fmt`, `cargo clippy --locked --all-targets
-- -D warnings` and `cargo test --release --locked`. For scheduling or
checkpoint changes, compare complete reports from recorded frames against
direct replay at the same virtual times and repeat the volume run.

Keep project documentation under [docs/](docs/README.md), except the main
README. Follow [law 18](docs/engineering/LAWS.md) for current explanations,
rendered charts and their verification. In the same change, update the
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

For edits to [priorities](docs/engineering/priorities.md), follow
[law 10](docs/engineering/LAWS.md), including its exception for factual
corrections to descriptions of already approved implementations.
Before implementing a capability or changing its semantics, follow law 11.
Document and obtain approval for the design, including state
ownership, input assumptions, information lost, cost and a paired test.
Keep the [capability evidence table](docs/formal/coverage.md#capability-evidence)
in sync with the registry. A new group must resolve to a design, formal
rule and executable control. Update the actual tests for each changed ID.

For optimizations, compare exit status and complete deterministic outputs
against the reference implementation. Include an independent calculation
and cases with identical marginal measurements but different outcomes.
Ask an independent reviewer to construct traffic patterns that the optimization
might incorrectly merge. Record the prediction, result and unresolved
assumptions. Block the optimization on any discrepancy.

## Using and demonstrating RLab

The [coding agent](docs/manual/agent.md) operates RLab. It establishes a
versioned model once, maintains it with the services and infrastructure,
and brings evidence back to the engineer reviewing a change. Look for an
existing scene, scenarios and invariants before creating a model.

Write the README for engineers deciding whether to adopt RLab. Lead with
the review decision and the infrastructure mechanism. Use Studio screenshots
from the actual recording to connect the system view to a request and the
resource that stopped it.

For a flagship demonstration, model at least 100 services whose work
affects an external request. Count services separately from replicas and
databases. Verify participation with observed calls and isolated changes
to each service. Choose distinct workloads that do different work and
compete at several points. A hundred copies of one client with different
names and timings cannot demonstrate this. Show where requests branch,
which replies they must wait for and how one workload changes another.
Vary one source of contention at a time to test the explanation.

Trace each journey through the recording. Report the longest chain of
parent-to-child network calls separately from the total calls, including
parallel branches and retries. Explain any missing or truncated paths.
Keep small examples for teaching a rule or testing a boundary.
For a recording, follow the
[terminal walkthrough skill](.agents/skills/terminal-walkthrough/SKILL.md).

## Mandatory independent review

For every RLab change, including documentation, examples, tests, tooling and
contributor instructions, the main agent must dispatch an independent agent
that did not implement the change. The reviewer must read the
[engineering laws](docs/engineering/LAWS.md) at `rlab/docs/engineering/LAWS.md`
and inspect the complete diff against each applicable law as written.
Actively and reasonably seek violations, counterexamples and consequential
omissions in proportion to the scope and risk. Report findings, supporting
evidence and affected laws directly to the main agent. A clean review must
state what was examined and how it was verified.

The main agent evaluates each finding. It may correct the change, rebut a
finding with evidence or advocate a specific exception to the human reviewer.
Present the law, rationale, benefit, consequences, alternatives and remaining
disagreement. Only the maintainer may authorize an exception.

Record the reviewed base and head, findings, dispositions and verification.
Changes invalidate final sign-off. Independently review the final diff and
verify consequential corrections. Disclose all unresolved findings. Do not
declare completion while an applicable violation remains unresolved or final
independent review is missing. Keep all affected docs up to date.
