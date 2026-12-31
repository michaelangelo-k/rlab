"""Navigate a failed operation by identity, independent of rounded timestamps."""

import tempfile
import unittest
from pathlib import Path

from bridge import PROJECT, Workspace
from test_support import steady


def record(ws: Workspace) -> int:
    # Each launch creates one edge and one origin operation. All 26
    # requests per ms fail after two ms, including the final drain.
    docs = {
        "scene": """actors:
  - id: actor_edge
    name: edge
    workers: 100
    routes: [{id: route_get, endpoint_name: get, protocol: http1, latency_ms: {p0: 2, p100: 2}}]
    connections:
      - target: origin
        protocol: http1
        timeout_ms: 20
        pool: {size: 100}
  - id: actor_origin
    name: origin
    workers: 100
    routes: [{id: route_fetch, endpoint_name: fetch, protocol: http1, latency_ms: {p0: 2, p100: 2}, response_class: 5xx}]
""",
        "scenarios": """scenarios:
  - name: load
    duration: 2ms
    workload: [{id: traffic_edge_get, journey: edge.get, rps: 26000}]
    journeys: [{entry: edge.get, calls: [{id: step, target: origin.fetch}]}]
""",
        "invariants": "invariants: []",
    }
    return steady(ws, docs)


class FailureWindowTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.ws = Workspace(PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples")
        cls.recording = record(cls.ws)

    def losses(self, key: int, start: float, end: float, **params):
        return self.ws.request({"action": "losses", "id": key, "from": start, "to": end, **params})

    def test_adjacent_windows_and_interleaved_failures(self):
        self.assertEqual(self.losses(self.recording, 0, 2)["events"], [])
        first = self.losses(self.recording, 2, 3)
        self.assertTrue(all(2 <= e["tick_ms"] < 3 for e in first["events"]))
        self.assertEqual(first["next_offset"], 50)
        tail = self.losses(self.recording, 2, 3, offset=first["next_offset"])
        self.assertIsNone(tail["next_offset"])
        events = first["events"] + tail["events"]
        self.assertEqual(len(events), 52)
        self.assertEqual(len({e["tick_ms"] for e in events}), 26)
        self.assertEqual({e["kind"] for e in events}, {"downstream", "5xx"})
        self.assertEqual(len({e["root"] for e in events}), 26)
        self.assertEqual(len({e["operation"] for e in events}), 52)
        # Filtering must precede pagination. Each of these cohorts has 26 rows.
        selected = self.losses(self.recording, 2, 3, target="origin.fetch")
        self.assertEqual(selected["events"], [e for e in events if e["target"] == "origin.fetch"])
        self.assertIsNone(selected["next_offset"])
        by_kind = self.losses(self.recording, 2, 3, kind="5xx")
        self.assertEqual(by_kind["events"], selected["events"])
        one = selected["events"][-1]
        one_request = self.losses(self.recording, 2, 3, root=one["root"])
        self.assertEqual(one_request["events"], [e for e in events if e["root"] == one["root"]])
        # The recording ends one picosecond after the last reply.
        # Its last window is shorter than one millisecond.
        end = self.ws.request({"action": "library"})["runs"][self.recording]["meta"]["end_ms"]
        self.assertEqual(end, 3.961538462)
        later = self.losses(self.recording, 3, end, target="edge.get")
        self.assertEqual(len(later["events"]), 26)
        self.assertTrue(all(3 <= e["tick_ms"] < 4 for e in later["events"]))
        self.assertTrue({e["root"] for e in events}.isdisjoint(e["root"] for e in later["events"]))

    def test_invalid_queries_cannot_expand_to_all_time(self):
        for start, end in [(False, 1), (-1, 1), (2, 2), (3, 2), (1, 4), (1, 5)]:
            with self.subTest(start=start, end=end), self.assertRaises(ValueError):
                self.losses(self.recording, start, end)
        with self.assertRaisesRegex(ValueError, "target"):
            self.losses(self.recording, 2, 3, target="unknown")
        with self.assertRaises(ValueError):
            self.losses(self.recording, 2, 3, offset=-1)

    def test_trace_accepts_decimal_dom_keys_and_preserves_page_boundaries(self):
        query = {"action": "trace", "id": self.recording, "root": "1"}
        self.assertEqual(len(self.ws.request(query)["events"]), 4)
        tail = self.ws.request({**query, "offset": 3})
        self.assertIsNone(tail["next_offset"])
        self.assertEqual([e["kind"] for e in tail["events"]], ["downstream"])
        largest = str(2**64 - 1)
        self.assertEqual(self.ws.request({**query, "root": largest})["events"], [])
        for bad in [True, -1, 1.5, " 1", "1e0", str(2**64)]:
            with self.subTest(root=bad), self.assertRaises(ValueError):
                self.ws.request({**query, "root": bad})

    def test_follow_exact_identity_across_a_rounded_time_window(self):
        rows = self.losses(self.recording, 2, 3, target="origin.fetch")["events"]
        for row in (rows[0], rows[-1]):
            anchor = {
                "action": "follow",
                "id": self.recording,
                "logical_operation": row["logical_operation"],
                "kind": row["kind"],
            }
            trace = self.ws.request(anchor)
            self.assertEqual({e["logical_root"] for e in trace["events"]}, {row["logical_root"]})
            self.assertIn(row, trace["events"])
            with self.assertRaises(ValueError):
                self.ws.request({**anchor, "logical_operation": "not-an-operation"})
