---
name: terminal-walkthrough
description: Record, review or revise a narrated rlab CLI walkthrough. Introduce the system with a terminal diagram, follow a request across it, then use measured results, a focused replay and a control to explain a decision.
---

# Walk through a system in the terminal

The viewer knows distributed systems and has never seen this one. Start by drawing the part of the system that matters to someone using it. When the viewer knows where a request goes and which limit matters, introduce the change. Read [three worked openings](references/teaching.md) and [the timestamped Superlogical study](references/superlogical.md).

## Plan the explanation

| Stage | What the viewer should understand |
| --- | --- |
| Context | Who is trying to do what? A shopper looks up a product, then checks its price at checkout. |
| Architecture | Which services are involved? Place the caller on the left. Draw each participating service or database as a named box. Use a single box for a resource they share. |
| Journey | Follow the arrows left to right. Highlight each handoff as you explain what the recipient does. Bring in a second path only when its shared dependency is clear. |
| Constraints | Which component owns the limit? Put the limit beside its owner. Explain whether it applies per process, per connection or to the whole service. |
| Motivation | Why would a reasonable engineer propose this change? Introduce the pressure, the current setting and the alternative. State what could improve and what else to watch. |
| Experiment | Show the relevant YAML, the exact command and what stays fixed across runs. Identify the simulation and its assumptions. |
| Observation | Establish how many requests were affected over what period. Show the customer outcome alongside the resource or dependency under pressure. |
| Explanation | Follow the evidence back to the diagram. Inspect the moment the outcomes diverge. One trace can explain a mechanism after the aggregate effect is clear. |
| Control | Change one input in Vim or repeat a previous configuration. Rerun and keep the affected metric in the same position. Explain any remaining failure. |
| Conclusion | What decision does this evidence support? State the tested conditions that limit the answer. |

Use those stages to organize one continuous explanation. Keep section titles and the checklist out of the film. Speak in the language of the modeled system. Say “payment service”, “one search replica”, “the database” or “the client’s connection pool”. Reserve simulator terminology for implementation guides.

## Prepare the evidence

Use the [scene](../../../docs/manual/scene.md) and
[scenario](../../../docs/manual/scenarios.md) files from the same
checkout. When showing YAML, keep the service name, route or operation
and protocol visible with the property being changed. Confirm the
qualified names and protocols in `rlab describe scene.yaml scenarios.yaml --json`
under `nodes[].routes` and `nodes[].declarations`. A selector such as
`--journey buy` may use an alias. Follow its `entry` to identify the
actual route before drawing it.

1. Build with `cargo build --release --locked` in the project directory. Put `target/release` on a temporary shell's path. Copy the example into scratch space. Use an isolated home, clean history and short prompt showing the case. Keep personal paths, hostnames, credentials and unrelated tabs out of frame.
2. Run the existing configuration and the proposal with the same workload, seed and objectives. Save all outputs and exit statuses. Verify the denominator, time units, number of attempts and the first affected caller. Investigate surprises before scripting. A control can already have an unrelated violation.
3. Sketch the causal path using `rlab describe` and the input files. For a large system, select a journey or draw a labeled excerpt. Check every arrow and quantity against the files. A viewer must be able to follow a fork, a dependency and a join. An omitted dependency must never look like a direct call. Use a visibly grouped box or label a simplified path.
4. Choose an observation that separates two explanations. An idle database worker alongside a rejected connection distinguishes open sessions from active queries. For a replica sweep, state the tested range, repeat at a boundary and check whether intermediate settings behave differently. A range of fixed deployments says nothing about the timing of an autoscaler.
5. Produce charts from actual output. Label the quantity, units, population, time bucket and whether the value is a count, peak or percentile. Use common scales for comparisons. Show a threshold only if the configuration or measurement justifies it. Distinguish an interval with no measurements from a measured zero.

## Record and review

- Work in landscape at 1920 × 1080 or higher, 16:9. Use a real terminal or capture a real pseudoterminal and replay the bytes through a terminal emulator. Try 90 columns by 22 rows at 32 px. Record actual commands, edits and outputs. A prepared diagram or rendered chart may use a matching terminal aesthetic. Label explanatory material and keep it distinct from CLI output.
- Put the first useful diagram on screen immediately. Teach on that surface as if drawing at a desk. Reveal or select one connection at a time, keeping earlier boxes in place. If the view changes, carry the same route, time or metric into the next view. Every highlight should tell the viewer where to look for the next fact.
- Use connected sentences. Allow a beat to read important numbers while they are visible. Explain a transition before introducing its result. Leave source attribution in the accompanying notes. Avoid attributing a synthetic measurement to a production system.
- Keep commands visible through their output. Show filters, especially when they hide rows. Use a recorded run and the same scenario for related charts and inspections. Label virtual time. Preserve execution order when adjusting typing speed and reading pauses. Keep the raw sessions, source version, inputs, captions, chart data and edit timings outside the repository.
- Review the exported opening, each transition and the end at normal speed and half size. With sound off, can you follow the journey and edit? With the image hidden, does each sentence explain why the next step follows? Check captions, wrapping, cuts, prompts and private content. Verify video dimensions, audio and duration with `ffprobe`. Rerun the commands on the delivered build and compare the reported values.

When the maintainer flags a confusing moment, identify the first missing connection. Update the worked example or instruction, test the change on an actual terminal take and replace superseded advice.
