"""Verify the rolling rights slowdown against a matched release-engine replay."""

import json
import tempfile
import unittest
from pathlib import Path

from backpressure import backpressure
from bridge import PROJECT, Workspace


class BackpressureTest(unittest.TestCase):
    def test_pools_fill_and_drain_under_continuous_traffic(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        ws = Workspace(PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples")
        docs = backpressure()
        forecast = ws.model({"docs": docs, "describe": True})["workload"]["rights_rollout"]
        self.assertEqual(forecast["requests"], 1_024_000_000)

        # Compress the calendar to 800 ms. Preserve all 2,048 streams, rates,
        # read penalties, capacities and deadlines in both recordings.
        traffic = json.loads(docs["scenarios"])
        case = traffic["scenarios"][0]
        case["duration"] = "800ms"
        for event in case["events"]:
            for key in ("at", "duration"):
                event[key] = f"{int(event[key].removesuffix('ms')) // 125}ms"

        def run(name):
            docs["scenarios"] = json.dumps(traffic)
            return ws.model(
                {
                    "name": name,
                    "docs": docs,
                    "scenario": "rights_rollout",
                    "replicas": [],
                }
            )["id"]

        slow = run("Rolling slowdown")
        report = ws.contents(slow)["report"]
        self.assertEqual(report["requests"], 8_192_000)
        self.assertGreater(report["failed_requests"], 0)
        self.assertIn(
            "user.nyc_edge_01.license.availability nyc_edge_01.license", report["violations"]
        )
        routes = report["routes"]
        self.assertGreater(routes["nyc_rights.read"]["reasons"]["deadline"], 0)
        self.assertGreater(routes["nyc_web.issue"]["reasons"]["queue_full"], 0)
        self.assertGreater(routes["nyc_edge_01.license"]["reasons"]["downstream"], 0)
        self.assertEqual(routes["nyc_edge_01.video"]["failures"], 0)

        view = ws.request({"action": "motion", "id": slow})
        rows = {r["name"]: r for r in view["rows"]}
        self.assertEqual(len(rows), 304)
        db, web = rows["nyc_rights"], rows["nyc_web"]
        pool = next(
            e for e in view["edges"] if e["source"] == "nyc_web" and e["target"] == "nyc_rights"
        )
        width = view["width"]
        early, late = 250 // width, 450 // width
        # 96 leased sessions compete for 72 workers. Each issuer has 64
        # workers but only 48 leases, leaving 16 waiting for a connection.
        self.assertEqual((db["inflight"][early], db["queue"][early]), (72, 24))
        self.assertEqual((pool["busy"][early], pool["waiting"][early]), (48, 16))
        self.assertEqual(pool["full"][early], width)
        self.assertEqual(web["queue"][early], 24)
        self.assertGreater(web["failed"][early], 0)
        self.assertEqual(rows["atl_web"]["failed"][early], 0)
        self.assertEqual(web["failed"][late], 0)
        self.assertGreater(rows["atl_web"]["failed"][late], 0)

        # 16 license calls/ms need 32 workers at the normal 2 ms latency.
        # Check recovery before the final arrivals, while demand is unchanged.
        for i in (100 // width, 650 // width):
            self.assertEqual(view["requests"][i], 10_240 * width)
            self.assertEqual(view["failedRequests"][i], 0)
            self.assertEqual(db["inflight"][i], 32)
            self.assertEqual(pool["busy"][i], 16)
            self.assertFalse(any(row["queue"][i] for row in rows.values()))
            self.assertFalse(any(edge["waiting"][i] for edge in view["edges"]))

        case["events"] = []
        control = ws.contents(run("No slowdown"))["report"]
        self.assertEqual(control["requests"], report["requests"])
        self.assertEqual(control["failed_requests"], 0)
        self.assertEqual(control["violations"], {})
