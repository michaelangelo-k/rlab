"""Check the first failed request and a matched healthy run with the release engine."""

import json
import tempfile
import unittest
from pathlib import Path

from bridge import PROJECT, Workspace
from cascade import cascade


class CascadeTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.ws = Workspace(
            PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples"
        )

    def test_slow_catalog_backlog_and_recovery(self):
        docs = cascade()
        traffic = json.loads(docs["scenarios"])
        case = traffic["scenarios"][0]
        self.assertEqual(len(case["journeys"]), 2688)

        def run(name, detailed=False):
            return self.ws.model(
                {
                    "docs": docs,
                    "name": name,
                    "scenario": "catalog_slowdown",
                    "replicas": [],
                    "details": detailed,
                }
            )["id"]

        faulted = run("Slow catalog", detailed=True)
        result = self.ws.contents(faulted)
        report = result["report"]
        self.assertGreater(report["failed_requests"], 0)
        # Each lost entry traverses six HTTP services on its way to a database.
        # Cancelled siblings contribute separate operations, not extra lost requests.
        downstream = sum(r["reasons"].get("downstream", 0) for r in report["routes"].values())
        self.assertEqual(downstream, 6 * report["failed_requests"])

        first = result["first"][0]
        self.assertEqual(first["target"], "yyz_catalog.reserve")
        trace = self.ws.request({"action": "trace", "id": faulted, "root": first["root"]})
        calls = [e for e in trace["events"] if e["kind"] == "start"]
        failures = [e for e in trace["events"] if e["kind"] != "start"]
        # The client waits 12 ms for a lease. Its six callers fail on the same tick.
        self.assertEqual(first["tick_ms"] - calls[-1]["tick_ms"], 12)
        self.assertEqual([e["kind"] for e in failures], ["acquire_timeout"] + ["downstream"] * 6)
        self.assertEqual({e["tick_ms"] for e in failures}, {first["tick_ms"]})
        self.assertEqual([e["target"] for e in failures], [e["target"] for e in reversed(calls)])

        # Once the database fills, its workload must account for all leased sessions.
        # Inspect the peak and two adjacent healthy periods while arrivals continue.
        frames = self.ws.exchange(
            ("recording.open", {"path": self.ws.runs[faulted]["path"]}),
            *(("simulation.inspect", {"at_ms": t}) for t in (599, 719, 1439)),
        )
        before, peak, after = [f["data"][0]["snapshot"]["actors"] for f in frames[1:]]
        for actors in (before, after):
            self.assertEqual(actors["yyz_catalog-0"]["queued"], 0)
        db = peak["yyz_catalog-0"]
        self.assertEqual((db["busy"], db["queued"]), (16, 24))
        pools = [
            peak[f"yyz_{client}-{i}"]["pools"]["yyz_catalog"]
            for client in ("quotes", "lookup")
            for i in range(2)
        ]
        self.assertEqual(sum(p["busy"] for p in pools), db["busy"] + db["queued"])
        self.assertGreater(sum(p["waiting"] for p in pools), 0)

        # Remove only the injected latency. Traffic, capacities and deadlines stay fixed.
        case["events"] = []
        docs["scenarios"] = json.dumps(traffic)
        control = self.ws.contents(run("Healthy"))["report"]
        self.assertEqual(report["requests"], control["requests"])
        self.assertEqual(control["failed_requests"], 0)
