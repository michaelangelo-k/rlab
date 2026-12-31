# Accepted limitations

Each addition or expansion requires the maintainer's explicit approval
under [engineering law 9](LAWS.md). Discuss proposals in review first.

| Decision | Consequence today | What would close it |
| --- | --- | --- |
| Prerequisites require every named copy to succeed | [The dependency tests](../../tests/formal.rs) model retries and joint success. A quorum read that returns after two of three replies would wait too long. | Define quorum and loser cancellation semantics, then test responses on both sides of the quorum boundary. |
| Formal verification of the Rust implementation is deferred | Mathematical arguments and small-state exploration can miss implementation defects. Contributors must exercise the actual engine with independent examples, negative controls and peer review. | Reassess mature verification tools and demonstrate a checked correspondence between the production event loop and the mathematical transition. |
| Independent validation against held-out production data is deferred | Calibration fits supplied baselines. The examples cannot predict a specific deployment without measurements. | Compare held-out traces and measurements with simulated distributions. |
| Protocol subsets | Connection behavior is modeled at request level. See [protocols](../reference/protocols.md) for omissions. | Add features individually against primary specifications and conformance tests. |
| An abandoned PostgreSQL query in the receiver queue or on a worker retains its lease until completion or cancellation | [The cancellation tests](../../tests/lifecycles.rs) distinguish a draining session from an HTTP connection that closes immediately. A database client able to replace its socket immediately could have more local capacity than modeled. | Test both orderings against observed PostgreSQL client behavior. |
| Session opening is instantaneous and warm pools refill in stable order | In [the warm pool experiment](../../tests/fixtures/warm) all 360 reporting sessions open before the first checkout. Handshake cost and staggered startup could change which pool wins capacity. | Model establishment delay and bounded refill concurrency. Check a race between warming and foreground opens. |
| A route has one call list per scenario | Different callers of the same route get the same behavior. | Add validated request classes with observable branch frequencies. |
| Deployment counts stay fixed within each run | [Exploring replica ranges](../manual/exploration.md) can reveal a failing deployment. It cannot say whether an autoscaler reaches that size or how long its rollout takes. | Specify the controller, startup, scale-down and draining semantics before comparing to an observed rollout. |
| HTTP outcomes use one configured class per route | [The HTTP model](../reference/protocols.md) distinguishes a 4xx from a retryable 5xx. It cannot express a mix of codes such as 404 and 429 with different retry policies on the same route. | Add a distribution and explicit per-code policies, then check counts and retry decisions against an independent trace. |
| Checkpoints encode the complete mutable state, including active window samples | At high concurrency or with many elapsed windows, frequent checkpoints repeat data. See the [storage measurements](../performance/matrix.md). | Demonstrate a smaller encoding or incremental snapshots against byte-identical frame and query results, including corruption and restart tests. |
| Recording readers require the same engine release | A newer version can refuse a saved run. It remains reproducible with its original binary and inputs. | Define an explicit compatibility matrix and exercise migrations on fixtures from each supported version. |

## Evidence for resolved limitations

* **Submillisecond timing.** The [clock controls](../../src/world/execution_tests.rs)
  distinguish a reply at timeout from one arriving a picosecond earlier.
  [Recording controls](../../tests/recordings.rs) compare resumed and direct
  replay, including transitions at observation boundaries.
* **Draws independent of declaration order.** Stable stream and call IDs
  [address the draws](../architecture/explicit-inputs.md#addressing-a-draw).
  [Pairing controls](../../tests/paired.rs) exchange stream order and display
  names. [Execution controls](../../tests/showcases.rs) check the same failures
  after equivalent edits, including adding a disconnected service.
