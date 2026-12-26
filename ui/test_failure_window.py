"""Navigate a failed operation without mistaking a group for a single request."""

import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

from bridge import PROJECT, Workspace


def record(ws: Workspace, detailed: bool) -> int:
    # Each launch creates one edge and one origin operation. All 26
    # requests per ms fail after two ticks, including the final drain.
    docs = {
        "scene": """actors:
  - type: service
    name: edge
    workers: 100
    routes: [{endpoint_name: get, protocol: http1, local_work_ms: 0}]
    connections:
      - target: origin
        protocol: http1
        timeout_ms: 20
        pool: {size: 100}
  - type: service
    name: origin
    workers: 100
    routes: [{endpoint_name: fetch, protocol: http1, local_work_ms: 2, response_class: 5xx}]
""",
        "scenarios": """scenarios:
  - name: load
    duration: 2ms
    workload: [{journey: edge.get, rps: 26000}]
    journeys: [{entry: edge.get, calls: [{target: origin.fetch}]}]
""",
        "invariants": "invariants: []",
    }
    return ws.model(
        {
            "docs": docs,
            "name": "Origin errors",
            "scenario": "load",
            "replicas": [],
            "details": detailed,
        }
    )["id"]


class FailureWindowTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.ws = Workspace(PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples")
        cls.grouped = record(cls.ws, False)
        cls.detailed = record(cls.ws, True)

    def losses(self, key: int, start: int, end: int, **params):
        return self.ws.request({"action": "losses", "id": key, "from": start, "to": end, **params})

    def test_adjacent_windows_and_interleaved_failures(self):
        self.assertEqual(self.losses(self.detailed, 0, 2)["events"], [])
        first = self.losses(self.detailed, 2, 3)
        self.assertEqual(first["mode"], "detailed")
        self.assertEqual(first["next_offset"], 50)
        tail = self.losses(self.detailed, 2, 3, offset=first["next_offset"])
        self.assertIsNone(tail["next_offset"])
        events = first["events"] + tail["events"]
        self.assertEqual(len(events), 52)
        self.assertEqual({e["tick_ms"] for e in events}, {2})
        self.assertEqual({e["kind"] for e in events}, {"downstream", "5xx"})
        self.assertEqual(len({e["root"] for e in events}), 26)
        self.assertEqual(len({e["operation"] for e in events}), 52)
        # Filtering must precede pagination. Each of these cohorts has 26 rows.
        selected = self.losses(self.detailed, 2, 3, target="origin.fetch")
        self.assertEqual(selected["events"], [e for e in events if e["target"] == "origin.fetch"])
        self.assertIsNone(selected["next_offset"])
        by_kind = self.losses(self.detailed, 2, 3, kind="5xx")
        self.assertEqual(by_kind["events"], selected["events"])
        one = selected["events"][-1]
        one_request = self.losses(self.detailed, 2, 3, root=one["root"])
        self.assertEqual(one_request["events"], [e for e in events if e["root"] == one["root"]])
        later = self.losses(self.detailed, 3, 4, target="edge.get")
        self.assertEqual(len(later["events"]), 26)
        self.assertEqual({e["tick_ms"] for e in later["events"]}, {3})
        self.assertTrue({e["root"] for e in events}.isdisjoint(e["root"] for e in later["events"]))

    def test_representative_only_available_in_the_followable_list(self):
        page = self.losses(self.grouped, 2, 3)
        self.assertEqual(page["mode"], "replay")
        self.assertEqual([e["count"] for e in page["events"]], [26, 26])
        self.assertEqual(len({e["root"] for e in page["events"]}), 1)
        self.assertEqual(len({e["operation"] for e in page["events"]}), 2)
        ordinary = self.ws.request({"action": "events", "id": self.grouped})
        self.assertEqual(len(ordinary["events"]), 4)
        self.assertTrue(all("root" not in e and "operation" not in e for e in ordinary["events"]))

    def test_invalid_queries_cannot_expand_to_all_time(self):
        for start, end in [(False, 1), (-1, 1), (2, 2), (3, 2), (1, 5)]:
            with self.subTest(start=start, end=end), self.assertRaises(ValueError):
                self.losses(self.grouped, start, end)
        with self.assertRaisesRegex(ValueError, "target"):
            self.losses(self.grouped, 2, 3, target="unknown")
        with self.assertRaises(ValueError):
            self.losses(self.grouped, 2, 3, offset=-1)

    def test_metrics_show_counts_without_followable_ids(self):
        # Metrics is a valid input recording mode, even though the editor
        # always writes checkpoints.
        inputs = {}
        for field, text in self.ws.contents(self.grouped)["docs"].items():
            path = self.ws.folder / f"{field}.yaml"
            path.write_text(text)
            inputs[field] = str(path)
        path = self.ws.folder / "metrics.rlab"
        self.ws.call("experiment.run", **inputs, scenario="load", mode="metrics", record=str(path))
        key = self.ws.add(path, "Metrics")["id"]
        page = self.losses(key, 2, 3)
        self.assertEqual(page["mode"], "metrics")
        self.assertEqual([e["count"] for e in page["events"]], [26, 26])
        self.assertTrue(all("root" not in e and "operation" not in e for e in page["events"]))
        with self.assertRaisesRegex(ValueError, "checkpoints"):
            self.ws.request({"action": "follow", "id": key, **page["events"][0]})

    def test_trace_accepts_decimal_dom_keys_and_preserves_page_boundaries(self):
        query = {"action": "trace", "id": self.detailed, "root": "1"}
        self.assertEqual(len(self.ws.request(query)["events"]), 4)
        tail = self.ws.request({**query, "offset": 3})
        self.assertIsNone(tail["next_offset"])
        self.assertEqual([e["kind"] for e in tail["events"]], ["downstream"])
        largest = str(2**64 - 1)
        self.assertEqual(self.ws.request({**query, "root": largest})["events"], [])
        for bad in [True, -1, 1.5, " 1", "1e0", str(2**64)]:
            with self.subTest(root=bad), self.assertRaises(ValueError):
                self.ws.request({**query, "root": bad})

    def test_missing_checkpoint_allows_only_verified_detailed_events(self):
        for detailed in [True, False]:
            key = record(self.ws, detailed)
            row = self.losses(key, 2, 3, target="origin.fetch")["events"][0]
            anchor = {"action": "follow", "id": key, **row}
            with closing(sqlite3.connect(self.ws.runs[key]["path"])) as db, db:
                change = db.execute("UPDATE blocks SET payload=X'00' WHERE kind='checkpoint'")
                self.assertEqual(change.rowcount, 1)
            if not detailed:
                with self.assertRaisesRegex(ValueError, "checkpoint"):
                    self.ws.request(anchor)
                continue
            trace = self.ws.request(anchor)
            self.assertTrue(trace["incomplete"])
            self.assertEqual(trace["requests"], [])
            self.assertIn("checkpoint", trace["warning"])
            self.assertEqual(len(trace["events"]), 4)
            self.assertIn(row, trace["events"])
            start = next(e for e in trace["events"] if e["kind"] == "start")
            with self.assertRaisesRegex(ValueError, "anchor"):
                self.ws.request({**anchor, **start})
            with self.assertRaises(ValueError):
                self.ws.request({**anchor, "operation": str(row["operation"] + 1)})

    def test_follow_one_member_from_a_failure_group(self):
        for key, count in [(self.grouped, 26), (self.detailed, 1)]:
            with self.subTest(key=key):
                row = self.losses(key, 2, 3, target="origin.fetch")["events"][0]
                anchor = {"action": "follow", "id": key, **row}
                trace = self.ws.request(anchor)
                self.assertEqual(trace["group_count"], count)
                self.assertEqual({e["root"] for e in trace["events"]}, {row["root"]})
                self.assertEqual(
                    [e["kind"] for e in trace["events"]], ["start", "start", "5xx", "downstream"]
                )
                self.assertEqual([e["tick_ms"] for e in trace["events"]], [0, 0, 2, 2])
                self.assertEqual({e["count"] for e in trace["events"]}, {1})
                self.assertEqual(
                    [(r["id"], r["parent"]) for r in trace["requests"]],
                    [(row["root"], None), (row["operation"], row["root"])],
                )
                with self.assertRaises(ValueError):
                    self.ws.request({**anchor, "tick_ms": 3})
