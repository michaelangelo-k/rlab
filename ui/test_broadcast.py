"""Cross-check a live-stream workload against the reference scheduler."""

import json
import tempfile
import unittest
from pathlib import Path

from bridge import PROJECT, Workspace
from broadcast import broadcast


class BroadcastTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.ws = Workspace(
            PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples"
        )

    def test_forecast(self):
        docs = self.ws.docs("broadcast")
        preview = self.ws.model({"docs": docs, "describe": True})["workload"]["live_final"]
        self.assertEqual(preview["requests"], 1_024_000_000)
        self.assertEqual(preview["duration_ms"], 100_000)
        self.assertEqual(preview["streams"], 2048)
        self.assertTrue(preview["large"] and preview["grouped"])
        with self.assertRaisesRegex(ValueError, "grouped"):
            self.ws.model(
                {
                    "name": "Too many traces",
                    "scenario": "live_final",
                    "docs": docs,
                    "replicas": [],
                    "details": True,
                }
            )

    def test_input_alone_exhausts_engine_budget(self):
        docs = self.ws.docs("broadcast")
        cases = json.loads(docs["scenarios"])
        cases["scenarios"][0]["duration"] = "200s"
        docs["scenarios"] = json.dumps(cases)
        with self.assertRaisesRegex(ValueError, "operation limit"):
            self.ws.model(
                {"docs": docs, "scenario": "live_final", "replicas": [], "name": "too many starts"}
            )

    def test_per_stream_carry_and_variable_rates(self):
        docs = self.ws.docs("broadcast")
        cases = json.loads(docs["scenarios"])
        case = cases["scenarios"][0]
        stream = {"journey": "nyc_edge_01.video", "rps": 3, "start": "100ms", "duration": "501ms"}
        case["workload"] = [stream, stream]

        def preview():
            docs["scenarios"] = json.dumps(cases)
            return self.ws.model({"docs": docs, "describe": True})["workload"]["live_final"]

        self.assertEqual(preview()["requests"], 2)
        self.assertFalse(preview()["large"])
        stream["rps"] = {
            "window": "100ms",
            "points": [{"percentile": "p50", "value": 3}, {"percentile": "p100", "value": 4}],
        }
        self.assertIsNone(preview()["requests"])

    def test_slowdown_and_capacity(self):
        # Exercise the same 2,048 input streams with an 80 ms slowdown.
        # 16 arrivals per ms need 80 leases at 5 ms. A cap of 64
        # loses one whole batch every five ticks, starting at t=14.
        runs = []
        for cap, losses, checks in [(64, 256, 20), (80, 0, 2), (96, 0, 0)]:
            docs = broadcast(cap)
            traffic = json.loads(docs["scenarios"])
            case = traffic["scenarios"][0]
            case["duration"] = "100ms"
            case["events"][0].update(at="10ms", duration="80ms")
            docs["scenarios"] = json.dumps(traffic)
            key = self.ws.model(
                {"docs": docs, "name": str(cap), "scenario": "live_final", "replicas": []}
            )["id"]
            runs.append(key)
            contents = self.ws.contents(key)
            report = contents["report"]
            self.assertEqual(report["requests"], 1_024_000)
            self.assertEqual(report["operations"], 1_075_200)
            self.assertEqual(report["failed_requests"], losses)
            self.assertEqual(report["routes"]["nyc_rights.read"]["failures"], losses)
            self.assertEqual(len(report["violations"]), checks)
            self.assertEqual(report["peak_connections"]["nyc_rights-0"], min(cap, 80))
            self.assertEqual(report["operation_ms"], report["occupancy_ms"])
            first = contents["first"]
            if losses:
                self.assertEqual(
                    first,
                    [
                        {
                            "target": "nyc_rights.read",
                            "tick_ms": 14,
                            "kind": "connection_limit",
                            "count": 16,
                        }
                    ],
                )
                page = self.ws.request({"action": "events", "id": key})
                self.assertEqual(page["events"][0], first[0])
                self.assertEqual(self.ws.frame(key, 14, "nyc_rights")["events"][0], first[0])
            else:
                self.assertEqual(first, [])
            tracks = [{"metric": "database.refused", "service": "nyc_rights"}]
            data = self.ws.request(
                {
                    "action": "series",
                    "id": key,
                    "from": 0,
                    "to": self.ws.runs[key]["meta"]["end_ms"],
                    "tracks": tracks,
                }
            )
            self.assertEqual(sum(p["count"] for p in data["tracks"][0]["points"]), losses)
        delta = self.ws.request({"action": "compare", "id": runs[-1], "before": runs[0]})
        self.assertTrue(delta["same_rules"] and delta["same_workload"])
        self.assertEqual(delta["failed_requests"]["delta"], -256)
