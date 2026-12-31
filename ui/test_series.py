"""Verify completion-time tracks against recordings from the release engine."""

import json
import math
import tempfile
import unittest
from pathlib import Path

from bridge import PROJECT, Workspace
from test_support import steady


class SeriesTest(unittest.TestCase):
    def test_fractional_buckets_cover_the_recording_once(self):
        from series import bucket_count

        # The binary float quotient is 7.000000000000001.
        self.assertEqual(bucket_count(0.07, 0.01), 7)
        self.assertEqual(bucket_count(0.070000001, 0.01), 8)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.ws = Workspace(
            PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples"
        )

    def record(self, scene, traffic):
        docs = {"scene": scene, "scenarios": traffic, "invariants": "invariants: []"}
        return steady(self.ws, docs)

    def test_native_resolution_includes_drain_and_long_runs_use_whole_buckets(self):
        scene = """actors:
  - id: actor_api
    name: api
    workers: 4
    routes: [{id: route_get, endpoint_name: get, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
"""
        for seconds, width, count in [(9, 50, 180), (12, 100, 120)]:
            with self.subTest(seconds=seconds):
                key = self.record(
                    scene,
                    f"""scenarios:
  - name: load
    duration: {seconds}s
    workload: [{{id: traffic_api_get, journey: api.get, rps: 1000}}]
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
  - id: actor_edge
    name: edge
    workers: 32
    routes:
      - {id: route_get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}
      - {id: route_moved, endpoint_name: moved, protocol: http1, latency_ms: {p0: 1, p100: 1}, response_class: 3xx}
      - {id: route_lost, endpoint_name: lost, protocol: http1, latency_ms: {p0: 2, p100: 2}, response_class: 5xx}
    connections:
      - {target: db, protocol: postgres_simple, timeout_ms: 10, pool: {size: 8}}
  - id: actor_db
    name: db
    workers: 16
    max_connections: 16
    operations: [{id: route_read, operation_name: read, protocol: postgres_simple, latency_ms: {p0: 2, p100: 2}}]
""",
            """scenarios:
  - name: load
    duration: 100ms
    workload:
      - {id: traffic_edge_get, journey: edge.get, rps: 1000}
      - {id: traffic_edge_moved, journey: edge.moved, rps: 1000}
      - {id: traffic_edge_lost, journey: edge.lost, rps: 1000}
    journeys: [{entry: edge.get, calls: [{id: step, target: db.read}]}]
""",
        )
        # One arrival per route per ms. The two-ms reads and errors leave
        # 48 completions each in [0, 50). Redirects contribute 49 successes.
        signals = self.ws.request({"action": "signals", "id": key})
        signals["duration"] = math.ceil(signals["duration"])
        signals["rows"].sort(key=lambda row: row["name"], reverse=True)
        self.assertEqual(
            signals,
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
            {
                "id": f"r{i}",
                "endpoint_name": f"get{i}",
                "protocol": "http1",
                "latency_ms": {"p0": 1, "p100": 1},
            }
            for i in range(16)
        ]
        actors = [
            {"id": f"a{i}", "name": f"api{i}", "workers": 8, "routes": routes} for i in range(256)
        ]
        traffic = """scenarios:
  - name: load
    duration: 1301ms
    workload: [{id: traffic_api255_get15, journey: api255.get15, rps: 1000}]
"""
        key = self.record(json.dumps({"actors": actors}), traffic)
        data = self.ws.request({"action": "signals", "id": key})
        self.assertEqual(math.ceil(data["duration"]), 1302)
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
