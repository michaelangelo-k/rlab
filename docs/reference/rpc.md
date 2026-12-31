# Standard input and output

[The API](api.md) uses JSON-RPC 2.0 with named parameters. Use one JSON
object per line with `--json`. The YAML transport uses `--yaml` and document
boundaries. Begin a YAML request with `---` and finish with `...` on
lines of their own. Replies use flow-style YAML with the JSON subset so
a decimal can keep every digit. Use decimal milliseconds or duration
strings when passing times. Match a recorded request by logical operation
even when display precision makes two times look identical.

Write a distinct `id` for each request and match responses by ID.
A single process retains one selected recording. `path` on a query selects
a different recording for that read.

For a long experiment set `async` to true. Use the returned `job` with
`experiment.progress` to see progress, then `job.result` with `wait` true
to consume the result once. Use `job.cancel` to request cancellation.
A second experiment on a busy process is rejected. Cancellation is observed
at execution checkpoints and cannot turn an incomplete run into a pass.
See the [stdio controls](../../tests/rpc.rs) for framing, errors, asynchronous
results and saved request inspection.
