# Dinner rush

The [deployment](../../examples/dinner-rush/scene.yaml) has 120 actors.
In the [three-minute scenario](../../examples/dinner-rush/scenarios.yaml)
the home page receives 200 requests/s before the rush. At 60 seconds
another 1,800 requests/s arrive. From 70 through 100 seconds the speed
database takes an extra 12 ms per operation.

From `examples/dinner-rush` inspect the dependency graph before running.

```sh
rlab describe scene.yaml scenarios.yaml --format mermaid
rlab run scene.yaml scenarios.yaml invariants.yaml --json
```

Trace the paths from discovery, quotes and directions to shared resources.
Compare [their availability windows](../../examples/dinner-rush/invariants.yaml)
before the slowdown, during it and after recovery. Distinguish requests
arriving during the slowdown from replies delivered during it. A lookup
is a separate operation. Repeated keys receive no cache discount.
