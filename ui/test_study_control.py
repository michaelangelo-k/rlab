"""Independent controls for the observation index and the two capacity policies."""

import json
import subprocess
import tempfile
import unittest
from pathlib import Path

from study import Call, Study, project, read_calls, source

ENGINE = Path(__file__).resolve().parents[1] / "target/release/rlab"


class ObservationControls(unittest.TestCase):
    def test_partial_trace_and_half_open_selection(self):
        study = Study(
            [
                Call("T_1", "0", "MS_1", "MS_2", "rpc", "a", 990, 100),
                Call("T_1", "0.1", "MS_2", "MS_3", "mc", "b", 999, 0),
                Call("T_1", "0.2", "MS_4", "MS_2", "db", "c", 1000, 99),
                Call("T_1", "0.3.1", "MS_2", "MS_1", "rpc", "d", 1001, 2),
            ]
        )
        # A wrong caller and a missing intermediate call both break the chain.
        trace = study.trace("T_1")
        self.assertEqual(["", "0", "", ""], [r["parent"] for r in trace["rows"]])
        self.assertEqual((990, 1099), (trace["start"], trace["end"]))
        service = next(r for r in study.overview["rows"] if r["name"] == "MS_2")
        self.assertEqual([2, 2], service["calls"][:2])
        self.assertEqual([1, 0], service["slow"][:2])
        self.assertEqual(3, service["peers"])
        self.assertEqual(100, service["p99"])
        # The selected interval includes call starts, even if they finish later.
        # Its trace link still describes the full observed extent of T_1.
        detail = study.detail("MS_2", 990, 1000)
        self.assertEqual([("MS_1", 1)], detail["incoming"])
        self.assertEqual([("MS_3", 1)], detail["outgoing"])
        self.assertEqual([0, 100, 100, 100], detail["times"])
        self.assertEqual(
            [{"id": "T_1", "t": 990, "calls": 4, "linked": 1, "duration": 109}],
            detail["traces"],
        )
        empty = study.detail("MS_2", 1002, 1100)
        self.assertEqual(
            (0, [], []), (empty["counts"], empty["times"], empty["traces"])
        )
        with self.assertRaises(ValueError):
            study.detail("MS_2", 1000, 1000)

    def test_a_valid_subset_cannot_impersonate_the_published_selection(self):
        header = "tid,idx,u,d,mode,iface,t,ms,nobs\n"
        row = "T_1,0,MS_1,MS_2,mc,item,179999,0,1\n"
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "subset.csv"
            path.write_text(header + row)
            self.assertEqual(179999, read_calls(path)[0].t)
            with self.assertRaisesRegex(ValueError, "S_78126003"):
                source(path)
            path.write_text(header + row + row)
            with self.assertRaisesRegex(ValueError, "unique"):
                read_calls(path)
            path.write_text(header + row.replace("179999", "180000"))
            with self.assertRaises(ValueError):
                read_calls(path)


class ProjectionControls(unittest.TestCase):
    def test_shared_pool_and_cache_direction(self):
        rows = [
            Call("T_1", "0", "MS_1", "MS_2", "rpc", "a", 0, 0),
            Call("T_2", "0", "MS_1", "MS_2", "rpc", "b", 0, 3),
            Call("T_3", "0", "MS_1", "MS_2", "rpc", "b", 0, 99),
            Call("T_4", "0", "MS_1", "MS_2", "mq", "a", 0, 60),
            Call("T_1", "0.1", "MS_2", "MS_3", "mc", "item", 0, 0),
            Call("T_5", "0", "MS_4", "MS_3", "mc", "item", 0, 0),
            Call("T_1", "0.2", "MS_2", "MS_5", "db", "get", 0, 500),
        ]
        docs = project(rows, scale=1000)
        actors = {a["name"]: a for a in docs["scene"]["actors"]}
        # Four offers per ms from three paths share one pool. The nearest-rank
        # median of 0, 3, 60, 99 is 3ms. MS_2 also dispatches one 20ms call per ms.
        self.assertEqual(
            {"MS_1": 13, "MS_2": 33, "MS_3": 3, "MS_4": 2, "MS_5": 21},
            {name: a["workers"] for name, a in actors.items()},
        )
        self.assertEqual(
            [("MS_1", "MS_2", 13), ("MS_2", "MS_5", 21), ("MS_4", "MS_3", 2)],
            sorted(
                (name, c["target"], c["pool"]["size"])
                for name, actor in actors.items()
                for c in actor["connections"]
            ),
        )
        for actor in actors.values():
            for c in actor["connections"]:
                self.assertEqual(("http1", 50), (c["protocol"], c["timeout_ms"]))
        journeys = docs["scenarios"]["scenarios"][0]["journeys"]
        self.assertEqual(6, len(journeys))
        local = [j["entry"] for j in journeys if not j["calls"]]
        self.assertEqual(1, len(local))
        self.assertTrue(local[0].startswith("MS_3.mc_from_MS_2_"))
        self.assertEqual(
            ["MS_2.receive"] * 3 + ["MS_3.receive", "MS_5.receive"],
            sorted(c["target"] for j in journeys for c in j["calls"]),
        )
        rules = docs["invariants"]["invariants"]
        self.assertCountEqual(
            [j["entry"] for j in journeys], [r["target"] for r in rules]
        )
        for rule in rules:
            self.assertEqual(
                ("success_rate", "99.9%", "10s"),
                (rule["metric"], rule["min"], rule["window"]),
            )

    def test_rate_rounding_window_boundary_and_stream_limit(self):
        # Two calls in seconds 0 and 2 give 32,768 / 3 rounded to 10,923/s.
        # The next five-second window contains 62 calls in one second.
        rows = [
            Call(f"T_{i}", "0", "MS_1", "MS_2", "rpc", "get", t, 1)
            for i, t in enumerate([999, 2000] + [5000] * 62)
        ]
        workload = project(rows)["scenarios"]["scenarios"][0]["workload"]
        self.assertCountEqual(
            [("0s", "3s", 10923), ("5s", "1s", 1000000), ("5s", "1s", 15808)],
            [(w["start"], w["duration"], w["rps"]) for w in workload],
        )

    def test_scan_budget_counts_the_connections(self):
        # n callers, one receiver, n pools and n streams need 3n + 1 scans
        # per tick. The projection reserves 180,100 ticks for the study.
        rows = [
            Call(f"T_{i}", "0", f"MS_{i}", "MS_0", "rpc", "get", 0, 1)
            for i in range(1, 1852)
        ]
        self.assertEqual(1851, len(project(rows[:-1])["scene"]["actors"]))
        with self.assertRaisesRegex(ValueError, "budget"):
            project(rows)

    def test_receive_route_uses_the_last_slot(self):
        rows = [
            Call(f"T_{i}", "0", "MS_1", "MS_2", "rpc", f"read{i}", 0, 1)
            for i in range(4096)
        ]
        docs = project(rows[:-1])
        self.assertEqual(4096, sum(len(a["routes"]) for a in docs["scene"]["actors"]))
        with self.assertRaisesRegex(ValueError, "budget"):
            project(rows)

    def test_active_second_capacity_with_release_engine(self):
        # 19 isolated seconds at 1 request/ms and one second at 3/ms.
        # Each operation holds a worker and a lease for two ticks. The 95th
        # percentile allows 3 slots, the peak allows 7. With 3 slots the last
        # burst alternates full acceptance and full rejection every tick.
        rows = [
            Call(f"T_{i}", "0", "MS_1", "MS_2", "rpc", "get", t, 2)
            for i, t in enumerate([5000 * j for j in range(20)] + [95000, 95000])
        ]
        baseline = project(rows, scale=1000)
        peak = project(rows, scale=1000, percentile=100)
        # With one quiet second removed, the 95th percentile of 19 active
        # seconds is the 19th. Including idle seconds would return 3 again.
        fewer = project(rows[1:], scale=1000)
        self.assertEqual(7, fewer["scene"]["actors"][0]["workers"])
        for name in ("invariants", "scenarios"):
            self.assertEqual(baseline[name], peak[name])
        for docs, slots, failures in [(baseline, 3, 1500), (peak, 7, 0)]:
            with self.subTest(slots=slots), tempfile.TemporaryDirectory() as folder:
                caller, target = docs["scene"]["actors"]
                self.assertEqual((slots, slots), (caller["workers"], target["workers"]))
                self.assertEqual(slots, caller["connections"][0]["pool"]["size"])
                files = []
                for name in ("scene", "scenarios", "invariants"):
                    path = Path(folder) / f"{name}.json"
                    path.write_text(json.dumps(docs[name]))
                    files.append(path)
                run = subprocess.run(
                    [ENGINE, "run", *files, "--json"],
                    text=True,
                    capture_output=True,
                    check=False,
                )
                self.assertEqual(1 if failures else 0, run.returncode, run.stderr)
                report = json.loads(run.stdout)[0]
                self.assertEqual(22000, report["requests"])
                self.assertEqual(failures, report["failed_requests"])
                self.assertEqual(44000 - failures, report["operations"])
                self.assertEqual(
                    22000 - failures, report["routes"]["MS_2.receive"]["attempts"]
                )
