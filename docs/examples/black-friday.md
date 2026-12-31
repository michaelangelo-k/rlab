# Search capacity during a sale

The [scene](../../examples/black-friday/scene.yaml) has 53 actors and
8 to 18 search replicas. The [sale](../../examples/black-friday/scenarios.yaml)
lasts six seconds. Between seconds one and four the two browse streams
offer a combined 24,000 requests/s and the two purchase streams offer
6,000 requests/s. [Both availability objectives](../../examples/black-friday/invariants.yaml)
require 99.9% in each one-second window.

From `examples/black-friday` run the following.

```sh
rlab plan scene.yaml scenarios.yaml invariants.yaml --json
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=8 --json
rlab run scene.yaml scenarios.yaml invariants.yaml --replicas search=18 --json
```

Read static headroom first. Each replica can own a separate pool, so a
larger search fleet can reserve more sessions. Check actual opens, refusals
and checkout outcomes before attributing a failure to that potential demand.
A sweep compares separately evaluated deployments. For a matched comparison,
materialize both counts and pass the original via `--baseline-scene`.
