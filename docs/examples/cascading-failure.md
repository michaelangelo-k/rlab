# When a directory slows down

In the [rollout](../../examples/cascading-failure/scenarios.yaml), 15,000
opens/s and 4,000 posts/s share a [105-actor deployment](../../examples/cascading-failure/scene.yaml).
The directory has four replicas with 560 workers each. From second one to
second three its processing time increases by a factor of 15.

From `examples/cascading-failure` run the following.

```sh
rlab run scene.yaml scenarios.yaml invariants.yaml --json
```

Check the [one-second availability objectives](../../examples/cascading-failure/invariants.yaml)
for `sync.open` and `messages.post` separately. The callers wait 130 and
180 ms respectively. Trace a failed call back to the first rejection or
timeout. Check how long abandoned calls still occupy resources. More
connections can move a bottleneck from a client pool to directory workers.

For a proposed fix, change one resource in a copy of the scene and pass
`--baseline-scene scene.yaml`. Check each traffic pattern and any missing
evidence before treating a change in one run as a fix.
