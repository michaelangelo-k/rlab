# RLab

Find reliability regressions before deployment. Describe an original deployment,
the change, the traffic and the checks that matter. RLab runs both deployments
with matching traffic and shows which requests the change breaks or recovers.

## Would a shorter HTTP timeout lose orders?

The API calls an orders service that usually replies in 4 ms. A proposed 5 ms
timeout looks safe. Hold the call for 3 ms longer during a 200 ms slowdown
and the API stops waiting before the orders service finishes.

```mermaid
sequenceDiagram
    participant U as Client
    participant A as API
    participant O as Orders
    U->>A: Submit order at 400 ms
    A->>O: Write
    alt 5 ms timeout
      A-->>U: Failure at 405 ms
      O--xA: Write finishes at 407 ms
    else 8 ms timeout
      O-->>A: Reply at 407 ms
      A-->>U: Success
    end
```

Run this from the project directory with a current Rust toolchain.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
cd examples/timeout
rlab run proposed.yaml scenarios.yaml invariants.yaml --baseline-scene scene.yaml --record proposed.rlab --bucket 10ms
rlab events proposed.rlab --target api.submit --failures-only --limit 3 --json
rlab inspect proposed.rlab --at 406ms
rlab run fixed.yaml scenarios.yaml invariants.yaml --baseline-scene scene.yaml
```

The first comparison exits 1. Its steady run fails 200 of 1,000 requests.
The original and the 8 ms change lose zero. The orders service continues
working after the client stops waiting, consuming another 400 worker-ms.
Look at the [matched runs](docs/architecture/paired-execution.md) for the other
traffic patterns. The recording holds the selected run and its comparison evidence.
Choose a fresh recording filename on the next run.

In [Studio](docs/manual/studio.md#reproduce-the-timeout-comparison),
compare the 5 ms and 8 ms deployments on this same run.

![Studio compares 200 failed requests at 5 ms with zero at 8 ms](docs/screenshots/timeout-comparison.png)

## Use your own system

* [Scene](docs/manual/scene.md) describes actors, protocol capabilities, capacity
  and response-time percentiles.
* [Scenarios](docs/manual/scenarios.md) specify demand, calls and disturbances.
* [Invariants](docs/manual/invariants.md) add objectives to built-in checks.

Use [Studio](docs/manual/studio.md) for interactive exploration, the
[CLI](docs/manual/cli.md) for repeatable experiments and the
[local API](docs/reference/api.md) for integration. See the [complete manual](docs/README.md)
or follow [how RLab runs a simulation](docs/architecture/execution.md).

This is a research preview. Inputs, reports and recordings can change between
versions. Keep the executable and inputs together to reproduce a result.
