"""A small paired experiment with a hand-computable pool limit."""

from __future__ import annotations

SCENE = """actors:
  - id: orders
    name: Orders
    workers: 64
    routes:
      - {id: submit, endpoint_name: submit, protocol: http1, latency_ms: {p0: 8, p100: 8}}
    connections:
      - {target: Payments, protocol: http1, pool: {size: 48}, timeout_ms: 20}
      - {target: Inventory, protocol: http1, pool: {size: 48}, timeout_ms: 20}
      - {target: Offers, protocol: http1, pool: {size: 48}, timeout_ms: 20}
  - id: payments
    name: Payments
    workers: 48
    routes:
      - {id: charge, endpoint_name: charge, protocol: http1, latency_ms: {p0: 5, p100: 5}}
    connections:
      - {target: Ledger, protocol: postgres_simple, pool: {size: 32}, timeout_ms: 15}
  - id: ledger
    name: Ledger
    workers: 32
    max_connections: 32
    operations:
      - {id: debit, operation_name: debit, protocol: postgres_simple, latency_ms: {p0: 2, p100: 2}}
  - id: offers
    name: Offers
    workers: 32
    routes:
      - {id: price, endpoint_name: price, protocol: http1, latency_ms: {p0: 1.5, p100: 1.5}}
  - id: inventory
    name: Inventory
    workers: 32
    routes:
      - {id: hold, endpoint_name: hold, protocol: http1, latency_ms: {p0: 2, p100: 2}}
"""
SCENARIOS = """scenarios:
  - name: peak
    duration: 5s
    workload:
      - {id: morning, journey: Orders.submit, rps: 120, duration: 2s}
      - {id: noon, journey: Orders.submit, rps: 1000, start: 2s, duration: 1s}
      - {id: afternoon, journey: Orders.submit, rps: 240, start: 3s, duration: 2s}
    journeys:
      - entry: Orders.submit
        calls:
          - {id: pay, target: Payments.charge}
          - {id: inventory, target: Inventory.hold}
          - {id: offers, target: Offers.price}
      - entry: Payments.charge
        calls: [{id: debit, target: Ledger.debit}]
"""
INVARIANTS = """invariants:
  - {name: availability, target: Orders.submit, window: 1s, metric: success_rate, min: 99%}
"""


def orders(fixed=False):
    return {
        "name": "Restored pool" if fixed else "Smaller pool",
        "docs": {
            "scene": SCENE if fixed else SCENE.replace("size: 32", "size: 1"),
            "scenarios": SCENARIOS,
            "invariants": INVARIANTS,
        },
        "baseline_scene": SCENE,
        "replicas": [],
        "scenario": "peak",
    }


def steady(ws, docs):
    origin = ws.model({"docs": docs, "scenario": "load", "name": "Control", "replicas": []})["id"]
    study = ws.contents(origin)["report"]["calibration"]
    run = next(r for r in study["runs"] if r["pattern"] == "steady")
    return ws.request({"action": "replay", "id": origin, "run_id": run["id"], "ticket": "test"})[
        "id"
    ]


def fractional_timeout(ws):
    docs = ws.docs("timeout")
    docs["scene"] = (
        docs["scene"]
        .replace("p0: 4, p100: 4", "p0: 0.25, p100: 0.25")
        .replace("timeout_ms: 10", "timeout_ms: 0.5")
    )
    docs["scenarios"] = (
        docs["scenarios"]
        .replace("1s", "10ms")
        .replace("1000", "4000")
        .replace("400ms", "4000µs")
        .replace("200ms", "2ms")
    )
    docs["invariants"] = docs["invariants"].replace("1s", "10ms")
    paths = {}
    for key, text in docs.items():
        path = ws.folder / (key + ".yaml")
        path.write_text(text)
        paths[key] = str(path)
    path = ws.folder / "quarters.rlab"
    ws.call(
        "experiment.run",
        **paths,
        scenario="slowdown",
        record=str(path),
        bucket_ms=0.25,
        checkpoint_ms=1,
    )
    return ws.add(path, "Quarter milliseconds")["id"]


def six_hour_timeout(ws):
    # Both recordings time out the call started 1 ps before the boundary.
    # Only the proposal times out the call three requests later.
    directory = ws.examples["timeout"]
    scenarios = ws.folder / "long.yaml"
    scenarios.write_text("""scenarios:
  - name: slowdown
    duration: 21600020ms
    workload:
      - {id: purchases, journey: api.submit, start: 21599999999999999ps, rps: 1000, timeout_ms: 20}
    journeys:
      - entry: api.submit
        calls: [{id: submit, target: orders.write}]
    events:
      - {target: orders, at: 21599999999999999ps, duration: 1ms, extra_ms: 8}
      - {target: orders, at: 21600002ms, duration: 1ms, extra_ms: 3}
""")
    invariants = ws.folder / "long-invariants.yaml"
    invariants.write_text("""invariants:
  - {name: availability, target: orders.write, metric: failures, max: 0, window: 6h}
""")
    path = ws.folder / "long.rlab"
    ws.call(
        "experiment.run",
        scene=str(directory / "proposed.yaml"),
        baseline_scene=str(directory / "scene.yaml"),
        scenarios=str(scenarios),
        invariants=str(invariants),
        scenario="slowdown",
        bucket_ms=2160000,
        checkpoint_ms=2160000,
        record=str(path),
    )
    return ws.add(path, "Boundary")["id"]


def mixed():
    return {
        "scene": """actors:
  - id: proxy
    name: api
    workers: 32
    routes: [{id: pay, endpoint_name: pay, protocol: http1, latency_ms: {p0: 2, p100: 2}}]
    connections:
      - {target: mix, protocol: http1, pool: {size: 5}, timeout_ms: 10}
      - {target: mix, protocol: postgres_simple, pool: {size: 6}, timeout_ms: 10}
  - id: mix
    name: mix
    workers: 32
    max_connections: 20
    routes: [{id: get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}]
    operations: [{id: read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 2, p100: 2}}]
""",
        "scenarios": """scenarios:
  - name: load
    duration: 10ms
    workload: [{id: traffic, journey: api.pay, rps: 1000}]
    journeys: [{entry: api.pay, calls: [{id: h, target: mix.get}, {id: p, target: mix.read}]}]
""",
        "invariants": "invariants: []",
    }


def partial_model():
    docs = {
        "scene": """actors:
  - id: api
    name: api
    workers: 100
    routes: [{id: checkout, endpoint_name: submit, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
  - id: auxiliary
    name: other
    workers: 100
    routes: [{id: fetch, endpoint_name: get, protocol: http1, latency_ms: {p99.9995: 1}}]
""",
        "scenarios": """scenarios:
  - name: live
    duration: 1s
    workload:
      - {id: main, journey: api.submit, rps: 20}
      - {id: auxiliary, journey: other.get, rps: 1000}
""",
        "invariants": """invariants:
  - {name: fast, target: api.submit, metric: latency, percentile: 50, max: 3ms, window: 1s}
""",
    }
    return {
        "name": "Partial",
        "docs": docs,
        "scenario": "live",
        "replicas": [],
        "baseline_scene": docs["scene"],
    }
