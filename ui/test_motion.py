"""Playback contrasts grant transitions, sampled pressure and terminal outcomes."""

import math
import tempfile
import unittest
from pathlib import Path

from bridge import PROJECT, Workspace
from motion import motion
from test_support import steady


class MotionTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.ws = Workspace(
            PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples"
        )

    def burst(self, *, count=6, latency=50, connections=2):
        docs = {
            "scene": f"""actors:
  - id: actor_api
    name: api
    replicas: 2
    workers: 2
    queue: {{capacity: 1}}
    routes: [{{id: route_get, endpoint_name: get, protocol: http1, latency_ms: {{p0: {latency}, p100: {latency}}}}}]
    connections:
      - target: db
        protocol: postgres_simple
        timeout_ms: 500
        pool: {{size: 1, queue_capacity: 1}}
  - id: actor_db
    name: db
    workers: 2
    max_connections: {connections}
    operations: [{{id: route_read, operation_name: read, protocol: postgres_simple, latency_ms: {{p0: {latency}, p100: {latency}}}}}]
""",
            "scenarios": f"""scenarios:
  - name: load
    duration: 1ms
    workload: [{{id: traffic_api_get, journey: api.get, rps: {count * 1000}}}]
    journeys: [{{entry: api.get, calls: [{{id: step, target: db.read}}]}}]
""",
            "invariants": "invariants: []",
        }
        key = steady(self.ws, docs)
        return self.ws.request({"action": "motion", "id": key})

    def test_replica_peaks_are_separate_from_total_grants_and_worker_queue(self):
        # The two replicas see requests spaced by 1/3 ms. Their first
        # leases start at 0 and 1/6 ms respectively. The second queue and
        # lease therefore cross the last 50 ms boundary by 1/6 ms.
        view = self.burst()
        self.assertEqual((view["width"], math.ceil(view["duration"])), (50, 151))
        self.assertEqual(view["requests"], [6, 0, 0, 0])
        self.assertEqual(view["failedRequests"], [0, 0, 0, 0])
        api, db = view["rows"]
        self.assertEqual((api["name"], db["name"]), ("api", "db"))
        self.assertEqual(api["queue"], [1, 1, 0, 0])
        self.assertEqual(api["inflight"], [2, 2, 2, 1])
        self.assertEqual(api["workerFull"], [50 - 0.333333333, 50, 0.166666666, 0])
        self.assertEqual(db["calls"], [0, 2, 2, 2])
        self.assertEqual(
            view["edges"],
            [
                {
                    "source": "api",
                    "protocol": "postgres_simple",
                    "target": "db",
                    "grants": [2, 2, 2, 0],
                    "busy": [1, 1, 1, 1],
                    "limit": 1,
                    "full": [50, 50, 50, 0.166666666],
                    # The last lease is still held at the fourth bucket's start.
                    "touch": [1, 1, 1, 1],
                    "waiting": [1, 1, 1, 0],
                }
            ],
        )

    def test_short_grants_do_not_invent_full_milliseconds(self):
        view = self.burst(count=2, latency=0.1)
        edge = view["edges"][0]
        self.assertEqual(edge["grants"], [2])
        self.assertEqual(edge["touch"], [1])
        self.assertEqual(edge["busy"], [1])
        self.assertEqual(edge["full"], [0.1])
        self.assertEqual(view["failedRequests"], [0])

    def test_refused_connection_fails_two_operations_but_only_one_request(self):
        view = self.burst(count=2, connections=1)
        api, db = view["rows"]
        self.assertEqual(view["edges"][0]["grants"], [2, 0])
        self.assertEqual(api["failed"], [1, 0])
        self.assertEqual(db["failed"], [1, 0])
        self.assertEqual(db["refused"], [1, 0])
        self.assertEqual(view["failedRequests"], [1, 0])

    def test_capacity_change_inside_bucket_and_failure_in_drain(self):
        docs = {
            "scene": """actors:
  - id: actor_api
    name: api
    workers: 2
    routes: [{id: route_get, endpoint_name: get, protocol: http1, latency_ms: {p0: 50, p100: 50}, response_class: 5xx}]
""",
            "scenarios": """scenarios:
  - name: load
    duration: 50ms
    events: [{target: api, at: 10ms, duration: 20ms, workers: 1}]
    workload: [{id: traffic_api_get, journey: api.get, rps: 1000, duration: 1ms}]
""",
            "invariants": "invariants: []",
        }
        key = steady(self.ws, docs)
        view = motion(self.ws, key)
        self.assertEqual(view["edges"], [])
        self.assertEqual(view["requests"], [1, 0])
        self.assertEqual(view["failedRequests"], [0, 1])
        api = view["rows"][0]
        self.assertEqual(api["workers"], [None, 2])
        self.assertEqual(api["workerFull"], [20, 0])

    def test_replica_series_crosses_point_budget_and_keeps_final_drain_tick(self):
        # 560 replicas × 181 buckets exceed the API's 100,000-point limit.
        # Round robin at one request/ms visits each replica at most once
        # per 50 ms interval. Each lease on a worker lasts exactly one ms.
        docs = {
            "scene": """actors:
  - id: actor_api
    name: api
    replicas: 560
    workers: 1
    routes: [{id: route_get, endpoint_name: get, protocol: http1, latency_ms: {p0: 1, p100: 1}}]
""",
            "scenarios": """scenarios:
  - name: load
    duration: 9s
    workload: [{id: traffic_api_get, journey: api.get, rps: 1000}]
""",
            "invariants": "invariants: []",
        }
        key = steady(self.ws, docs)
        view = motion(self.ws, key)
        self.assertEqual((view["width"], math.ceil(view["duration"])), (50, 9001))
        api = view["rows"][0]
        self.assertEqual(api["workerFull"], [1] * 180 + [0])
        self.assertEqual(api["calls"], [49] + [50] * 179 + [1])
