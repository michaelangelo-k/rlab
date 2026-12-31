# Predict an outcome before running the engine

## A caller can stop before its worker

Use [the timeout scene](../../examples/timeout/proposed.yaml). With one
arrival per millisecond, starts at 400 through 599 ms occupy a remote
worker for 7 ms each. At a 5 ms timeout this gives 200 failed replies and
200 × 2 = 400 worker-ms after timeout. At 406 ms the operation started
at 400 ms is still running. With an 8 ms timeout its reply arrives in time.
See [the CLI control](../../tests/showcases.rs).

## Connection occupancy and worker occupancy differ

One idle database session and one available worker allow a reuse without
an additional session. Opening a second connection can fail while that
worker is free. Conversely a timed-out caller can release its interest
while the receiver still holds a worker. The [pool model](../../tests/formal.rs)
enumerates a finite state space and rejects deliberately incorrect handoffs.

## A mean and a peak answer different questions

A single lease held for 2 ms inside a 10 ms observation window contributes
0.2 to the mean and reaches a peak of one. A grant returned at the same
instant contributes zero to the mean but still touches capacity. Compare
[recorded gauges](../../tests/recordings.rs) with the direct replay.

## Check the limits of each claim

The [transition specification](specification.md) defines the model.
The [proofs](proofs.md) apply under their stated premises.
[Executable controls](coverage.md) exercise the Rust implementation and
[performance checks](../performance/README.md) measure selected workloads.
A witness establishes a possible failure. The [paired analysis](../architecture/paired-execution.md)
reports the scope of any stronger conclusion.
