"""Observed dependencies preserve direction, original call starts and per-link evidence."""

import unittest

from adapters.study import Call, Study


class StudyGraphTest(unittest.TestCase):
    def setUp(self):
        self.study = Study(
            [
                Call("T_1", "0", "MS_1", "MS_2", "rpc", "read", 989, 910),
                Call("T_1", "1", "MS_1", "MS_2", "rpc", "read", 990, 99),
                Call("T_2", "0", "MS_1", "MS_2", "rpc", "read", 991, 0),
                Call("T_3", "0", "MS_1", "MS_2", "mq", "read", 992, 201),
                Call("T_4", "0", "MS_1", "MS_2", "rpc", "list", 993, 100),
                Call("T_1", "1.1", "MS_2", "MS_1", "mc", "cache", 994, 0),
                Call("T_1", "2", "MS_1", "MS_2", "rpc", "read", 999, 100),
                Call("T_1", "3", "MS_1", "MS_2", "mq", "read", 1000, 900),
            ]
        )

    def test_graph_counts_each_call_once_by_direction_and_start(self):
        self.assertEqual(
            [
                {
                    "source": "MS_1",
                    "target": "MS_2",
                    "calls": 5,
                    "slow": 3,
                    "p99": 201,
                    "modes": {"rpc": 4, "mq": 1},
                },
                {
                    "source": "MS_2",
                    "target": "MS_1",
                    "calls": 1,
                    "slow": 0,
                    "p99": 0,
                    "modes": {"mc": 1},
                },
            ],
            self.study.network(990, 1000)["edges"],
        )
        self.assertEqual({"edges": []}, self.study.network(1001, 180000))

    def test_link_evidence_is_scoped_to_the_directed_pair_and_interval(self):
        self.assertEqual(
            {
                "source": "MS_1",
                "target": "MS_2",
                "calls": 5,
                "slow": 3,
                "p99": 201,
                "modes": {"rpc": 4, "mq": 1},
                "traces": [
                    {"id": "T_3", "count": 1, "slow": 1, "max": 201},
                    {"id": "T_1", "count": 2, "slow": 1, "max": 100},
                    {"id": "T_4", "count": 1, "slow": 1, "max": 100},
                    {"id": "T_2", "count": 1, "slow": 0, "max": 0},
                ],
                "interfaces": [
                    {"name": "read", "mode": "rpc", "count": 3, "p99": 100},
                    {"name": "list", "mode": "rpc", "count": 1, "p99": 100},
                    {"name": "read", "mode": "mq", "count": 1, "p99": 201},
                ],
            },
            self.study.link("MS_1", "MS_2", 990, 1000),
        )

    def test_p99_pools_raw_samples_without_averaging_interface_percentiles(self):
        # 99 zero-latency observations and one outlier put rank 99 at zero.
        rows = [Call("T_1", str(i), "MS_1", "MS_2", "mc", "get", i, 0) for i in range(99)]
        rows.append(Call("T_2", "0", "MS_1", "MS_2", "rpc", "put", 179999, 500))
        link = Study(rows).link("MS_1", "MS_2", 0, 180000)
        self.assertEqual((100, 1, 0), (link["calls"], link["slow"], link["p99"]))
        self.assertEqual([0, 500], [item["p99"] for item in link["interfaces"]])

    def test_invalid_windows_and_unobserved_pairs(self):
        for start, end in [(-1, 1000), (990, 990), (1000, 990), (990, 180001)]:
            with self.assertRaises(ValueError):
                self.study.network(start, end)
            with self.assertRaises(ValueError):
                self.study.link("MS_1", "MS_2", start, end)
        with self.assertRaises(ValueError):
            self.study.link("MS_2", "MS_1", 999, 1001)
        with self.assertRaises(ValueError):
            self.study.link("MS_1", "MS_3", 990, 1000)


class PathEvidenceTest(unittest.TestCase):
    def test_one_best_contiguous_rpc_chain_per_trace_and_service_path(self):
        study = Study(
            [
                Call("T_1", "0", "A", "B", "rpc", "read", 1, 150),
                Call("T_1", "0.1", "B", "D", "db", "get", 2, 20),
                Call("T_2", "0.1", "A", "B", "rpc", "read", 1, 20),
                Call("T_2", "0.1.1", "B", "D", "db", "get", 2, 15),
                Call("T_2", "0.2", "A", "B", "rpc", "read", 3, 250),
                Call("T_2", "0.2.2", "B", "D", "db", "get", 4, 110),
                Call("T_2", "0.2.1", "B", "D", "db", "get", 4, 99),
                Call("T_2", "0.3", "A", "C", "rpc", "read", 3, 250),
                Call("T_2", "0.3.1", "C", "D", "db", "get", 4, 99),
                # The longest source call has no matching child.
                Call("T_1", "1", "A", "B", "rpc", "read", 7, 990),
            ]
        )
        self.assertEqual(
            {
                "hops": 2,
                "paths": [
                    {
                        "nodes": ["A", "B", "D"],
                        "traces": [
                            {"id": "T_2", "spans": ["0.2", "0.2.1"]},
                            {"id": "T_1", "spans": ["0", "0.1"]},
                        ],
                    },
                    {
                        "nodes": ["A", "C", "D"],
                        "traces": [{"id": "T_2", "spans": ["0.3", "0.3.1"]}],
                    },
                ],
            },
            study.witnesses("A", "D", 1, 8, 1, False),
        )

    def test_possible_path_with_no_matching_recorded_chain(self):
        study = Study(
            [
                Call("T_1", "1", "A", "B", "rpc", "read", 10, 4),
                Call("T_3", "0", "A", "B", "rpc", "read", 11, 4),
                Call("T_2", "1.1", "B", "D", "db", "get", 11, 0),  # different trace
                Call("T_1", "1.2.1", "B", "D", "db", "get", 11, 0),  # missing parent
                Call("T_1", "2", "A", "C", "rpc", "read", 11, 3),
                Call("T_1", "2.1", "B", "D", "db", "get", 11, 0),  # wrong endpoint
                Call("T_1", "1.1", "B", "D", "db", "get", 12, 0),  # upper boundary
            ]
        )
        self.assertEqual({"hops": 2, "paths": []}, study.witnesses("A", "D", 10, 12, 1, False))
        self.assertEqual({"hops": 2, "paths": []}, study.witnesses("A", "D", 11, 13, 1, False))
        self.assertEqual({"hops": None, "paths": []}, study.witnesses("D", "A", 10, 13, 1, False))
        self.assertEqual({"hops": 0, "paths": []}, study.witnesses("A", "A", 10, 13, 1, False))
        control = study.witnesses("A", "D", 10, 13, 1, False)
        self.assertEqual([{"id": "T_1", "spans": ["1", "1.1"]}], control["paths"][0]["traces"])

    def test_filters_change_shortest_distance_and_apply_to_links_not_individual_spans(self):
        study = Study(
            [
                Call("T_1", "0", "A", "B", "rpc", "read", 0, 5),
                Call("T_1", "0.1", "B", "D", "db", "get", 1, 1),
                Call("T_2", "0", "A", "B", "rpc", "read", 0, 100),
                Call("T_3", "0", "B", "D", "db", "get", 0, 101),
                Call("T_4", "0", "A", "C", "rpc", "read", 0, 9),
                Call("T_4", "0.1", "C", "D", "db", "get", 1, 1),
                Call("T_5", "0", "A", "D", "rpc", "direct", 2, 5),
            ]
        )
        direct = {"nodes": ["A", "D"], "traces": [{"id": "T_5", "spans": ["0"]}]}
        via = {"nodes": ["A", "B", "D"], "traces": [{"id": "T_1", "spans": ["0", "0.1"]}]}
        self.assertEqual({"hops": 1, "paths": [direct]}, study.witnesses("A", "D", 0, 3, 1, False))
        for minimum, slow in [(1, True), (2, False), (2, True)]:
            self.assertEqual(
                {"hops": 2, "paths": [via]}, study.witnesses("A", "D", 0, 3, minimum, slow)
            )
        self.assertEqual({"hops": None, "paths": []}, study.witnesses("A", "D", 0, 3, 3, False))
        for minimum, slow in [(0, False), (True, False), (1, "false")]:
            with self.assertRaises(ValueError):
                study.witnesses("A", "D", 0, 3, minimum, slow)
