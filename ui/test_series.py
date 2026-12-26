"""Verify completion-time tracks against recordings from the release engine."""

import json
import tempfile
import unittest
from pathlib import Path

from bridge import PROJECT, Workspace


class SeriesTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.ws = Workspace(
            PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples"
        )

    def record(self, scene, traffic):
        docs = {"scene": scene, "scenarios": traffic, "invariants": "invariants: []"}
        return self.ws.model(
            {"docs": docs, "name": "Replay", "scenario": "load", "replicas": []}
        )["id"]

    def test_native_resolution_includes_drain_and_long_runs_use_whole_buckets(self):
        scene = """actors:
  - type: service
    name: api
    workers: 4
    routes: [{endpoint_name: get, protocol: http1, local_work_ms: 1}]
"""
        for seconds, width, count in [(9, 50, 180), (12, 100, 120)]:
            with self.subTest(seconds=seconds):
                key = self.record(
                    scene,
                    f"""scenarios:
  - name: load
    duration: {seconds}s
    workload: [{{journey: api.get, rps: 1000}}]
""",
                )
                data = self.ws.request({"action": "signals", "id": key})
                self.assertEqual(data["width"], width)
                self.assertEqual(
                    data["rows"][0]["calls"], [width - 1] + [width] * (count - 1) + [1]
                )

    def test_outcomes_cross_bucket_boundaries_and_drain(self):
        key = self.record(
            """actors:
  - type: service
    name: edge
    workers: 32
    routes:
      - {endpoint_name: get, protocol: http1, local_work_ms: 0}
      - {endpoint_name: moved, protocol: http1, local_work_ms: 1, response_class: 3xx}
      - {endpoint_name: lost, protocol: http1, local_work_ms: 2, response_class: 5xx}
    connections:
      - {target: db, protocol: postgres_simple, timeout_ms: 10, pool: {size: 8}}
  - type: postgres
    name: db
    workers: 16
    max_connections: 16
    operations: [{operation_name: read, protocol: postgres_simple, local_work_ms: 2}]
""",
            """scenarios:
  - name: load
    duration: 100ms
    workload:
      - {journey: edge.get, rps: 1000}
      - {journey: edge.moved, rps: 1000}
      - {journey: edge.lost, rps: 1000}
    journeys: [{entry: edge.get, calls: [{target: db.read}]}]
""",
        )
        # One arrival per route per ms. The two-ms reads and errors leave
        # 48 completions each in [0, 50). Redirects contribute 49 successes.
        self.assertEqual(
            self.ws.request({"action": "signals", "id": key}),
            {
                "width": 50,
                "duration": 102,
                "rows": [
                    {"name": "edge", "calls": [145, 150, 5], "failed": [48, 50, 2]},
                    {"name": "db", "calls": [48, 50, 2], "failed": [0, 0, 0]},
                ],
            },
        )

    def test_route_limit_preserves_idle_actors_and_last_endpoint(self):
        routes = [
            {"endpoint_name": f"get{i}", "protocol": "http1", "local_work_ms": 1}
            for i in range(16)
        ]
        actors = [
            {"name": f"api{i}", "type": "service", "workers": 8, "routes": routes}
            for i in range(256)
        ]
        traffic = """scenarios:
  - name: load
    duration: 1301ms
    workload: [{journey: api255.get15, rps: 1000}]
"""
        key = self.record(json.dumps({"actors": actors}), traffic)
        data = self.ws.request({"action": "signals", "id": key})
        self.assertEqual(data["duration"], 1302)
        self.assertEqual(data["width"], 50)
        rows = {r["name"]: r["calls"] for r in data["rows"]}
        self.assertEqual(len(rows), 256)
        # 27 × 4,096 exceeds the metrics API's 100,000-point response limit.
        self.assertEqual(rows["api255"], [49] + [50] * 25 + [2])
        self.assertEqual(sum(map(sum, rows.values())), 1301)

        # A failure on the same timeline must not change its resolution.
        routes[-1]["response_class"] = "5xx"
        changed = self.record(json.dumps({"actors": actors}), traffic)
        failed = self.ws.request({"action": "signals", "id": changed})
        self.assertEqual(failed["width"], data["width"])
        self.assertEqual(sum(sum(row["failed"]) for row in failed["rows"]), 1301)
        control = self.ws.request({"action": "signals", "id": key})
        self.assertEqual(sum(sum(row["failed"]) for row in control["rows"]), 0)
