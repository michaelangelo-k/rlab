import unittest

from adapters.study import Call, Study, project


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

    def test_projection_includes_receiver_response_time(self):
        docs = project(self.rows)
        # Both endpoints of a forwarded call include its entire latency.
        for actor in docs["scene"]["actors"]:
            for route in actor["routes"]:
                delay = (
                    7
                    if "MS_2" in route["endpoint_name"]
                    or (actor["name"] == "MS_2" and route["id"] == "receive")
                    else 1
                )
                if route["endpoint_name"].startswith("mc_"):
                    delay = 1
                self.assertEqual({"p0": delay, "p100": delay}, route["latency_ms"])

    def test_exact_origin_of_direct_and_forwarded_entries(self):
        study = Study(self.rows)
        docs = project(self.rows)
        route_ids = {
            a["name"] + "." + r["endpoint_name"]: a["id"] + "." + r["id"]
            for a in docs["scene"]["actors"]
            for r in a["routes"]
        }
        for journey in docs["scenarios"]["scenarios"][0]["journeys"]:
            self.assertIn(route_ids[journey["entry"]], study.info["mapped_routes"])
            origin = study.entry_source(route_ids[journey["entry"]])
            self.assertEqual(len(origin["calls"]), 1)
            if not journey["calls"]:
                self.assertEqual("MS_2", origin["caller"])
                self.assertEqual("MS_3", origin["target"])
                self.assertEqual("T_1", origin["calls"][0]["id"])
                self.assertEqual("cache", origin["interface"])
                self.assertEqual("Direct cache demand · no caller pool", origin["explanation"])
            else:
                self.assertIsNone(origin["explanation"])
        self.assertIsNone(study.entry_source("MS_3.receive"))

    def test_unrelated_path_cannot_reassign_existing_route_and_stream_ids(self):
        extra = Call("T_3", "0", "MS_0", "MS_4", "rpc", "other", 0, 1)

        def identity(rows):
            docs = project(rows, scale=10)
            case = docs["scenarios"]["scenarios"][0]
            ingress = next(a for a in docs["scene"]["actors"] if a["name"] == "MS_1")
            route = next(
                r for r in ingress["routes"] if r["endpoint_name"].startswith("rpc_to_MS_2_")
            )
            stream = next(
                w for w in case["workload"] if w["journey"] == "MS_1." + route["endpoint_name"]
            )
            return ingress["id"], route["id"], stream["id"]

        self.assertEqual(identity(self.rows), identity([extra, *self.rows]))
