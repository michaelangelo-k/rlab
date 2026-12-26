import unittest

from study import Call, Study, project


class StudyTest(unittest.TestCase):
    def setUp(self):
        self.rows = [
            Call("T_1", "0", "MS_1", "MS_2", "rpc", "read", 0, 7),
            Call("T_1", "0.1", "MS_2", "MS_3", "mc", "cache", 5, 0),
            Call("T_2", "0.1", "MS_1", "MS_3", "mc", "cache", 3000, 4),
        ]

    def test_parent_with_same_trace_and_matching_endpoints_only(self):
        sample = Study(self.rows)
        self.assertEqual(["", "0"], [x["parent"] for x in sample.trace("T_1")["rows"]])
        self.assertEqual("", sample.trace("T_2")["rows"][0]["parent"])
        self.assertEqual(0, sample.trace("T_1")["rows"][1]["ms"])
        self.assertEqual(3, sum(sample.overview["bins"]))
        # Every interservice call touches both a caller and a destination.
        self.assertEqual(6, sum(sum(row["calls"]) for row in sample.overview["rows"]))

    def test_cache_abstraction_and_volume(self):
        docs = project(self.rows, scale=10)
        scenario = docs["scenarios"]["scenarios"][0]
        self.assertEqual(3, len(docs["invariants"]["invariants"]))
        self.assertEqual(30, sum(w["rps"] * int(w["duration"][:-1]) for w in scenario["workload"]))
        self.assertEqual(2, sum(bool(j["calls"]) for j in scenario["journeys"]))
        self.assertEqual(0, len(scenario["events"]))

    def test_synthetic_work_is_local_to_each_route(self):
        docs = project(self.rows)
        # A caller dispatches for one tick. Only the receiver does the
        # projected median work, including direct offers at the cache.
        work = {
            actor["name"] + "." + route["endpoint_name"]: route["local_work_ms"]
            for actor in docs["scene"]["actors"]
            for route in actor["routes"]
        }
        self.assertEqual(7, work.pop("MS_2.receive"))
        self.assertEqual(1, work.pop("MS_3.receive"))
        self.assertEqual([1, 1, 1], list(work.values()))
        self.assertNotIn("schema_version", docs["scene"])
        self.assertNotIn("schema_version", docs["scenarios"])

    def test_exact_origin_of_direct_and_forwarded_entries(self):
        study = Study(self.rows)
        for journey in project(self.rows)["scenarios"]["scenarios"][0]["journeys"]:
            origin = study.entry_source(journey["entry"])
            self.assertEqual(len(origin["calls"]), 1)
            if not journey["calls"]:
                self.assertEqual("MS_2", origin["caller"])
                self.assertEqual("MS_3", origin["target"])
                self.assertEqual("T_1", origin["calls"][0]["id"])
                self.assertEqual("cache", origin["interface"])
        self.assertIsNone(study.entry_source("MS_3.receive"))
