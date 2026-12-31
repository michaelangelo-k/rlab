"""Cross-check the workspace against the store example's independent predictions."""

import json
import math
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from decimal import Decimal
from pathlib import Path

from bridge import PROJECT, Workspace, witness_failure
from documents import write
from test_support import fractional_timeout, mixed, orders, six_hour_timeout


class WitnessTest(unittest.TestCase):
    def test_exact_attempt_start_with_retries_at_both_window_edges(self):
        boundary = Decimal(21_600_000)
        ps = Decimal("0.000000001")
        after = {"start_ms": boundary, "end_ms": boundary + 2 * ps}
        check = {"before": {"failures": 0}, "after": after}
        events = [{"target": "db.read", "logical_operation": str(i)} for i in range(4)]
        starts = [
            {**event, "kind": "retry" if i else "start", "tick_ms": boundary + (i - 1) * ps}
            for i, event in enumerate(events)
        ]

        def find(rows):
            return witness_failure(rows, check, None, lambda _: {"events": starts})

        self.assertIs(find(events), events[1])
        self.assertIs(find([events[0], events[2]]), events[2])
        # Two sibling attempts began in the window, but neither recorded
        # failure below belongs to those operations.
        self.assertIsNone(find([events[0], events[3]]))

    def test_existing_failures_require_evidence_of_a_newly_failed_root(self):
        check = {"before": {"failures": 1}, "after": {"start_ms": 0, "end_ms": 10}}
        events = [
            {
                "target": "api.read",
                "logical_root": label,
                "logical_operation": label,
                "root": i,
                "operation": i,
            }
            for i, label in enumerate(["old", "new"])
        ]

        def follow(event):
            self.assertIs(event, events[1])
            return {"events": [{**event, "kind": "start", "tick_ms": 0}]}

        self.assertIs(witness_failure(events, check, "new", follow), events[1])
        self.assertIsNone(witness_failure(events, check, None, follow))


class DocumentsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.temp.cleanup)
        cls.ws = Workspace(
            PROJECT / "target/release/rlab", Path(cls.temp.name), PROJECT / "examples"
        )

    def parse(self, docs):
        return self.ws.request({"action": "parse", "docs": docs})["tree"]

    def write(self, tree):
        return self.ws.request({"action": "write", "tree": tree})["docs"]

    def describe_and_validate(self, docs):
        graph = self.ws.model({"docs": docs, "describe": True})
        config = self.ws.model(
            {
                "docs": docs,
                "validate": True,
                "scenario": graph["scenarios"][0],
                "replicas": [f"{axis['name']}={axis['min']}" for axis in graph["axes"]],
            }
        )
        return graph, config

    def test_quarter_millisecond_frames_and_failure_windows(self):
        key = fractional_timeout(self.ws)
        frame = {"action": "frame", "id": key, "service": "orders"}
        # Every 250 us a worker starts. The first four delayed responses
        # are still running by 4.75 ms, even after the caller times out.
        self.assertEqual(self.ws.request({**frame, "tick": 4})["busy"], 1)
        self.assertEqual(self.ws.request({**frame, "tick": 4.75})["busy"], 4)
        page = self.ws.request({"action": "losses", "id": key, "from": 4.75, "to": 5})
        self.assertEqual({(e["tick_ms"], e["root"]) for e in page["events"]}, {(4.75, 35)})
        for tick in [True, -0.5, 0.0000000001, float("inf")]:
            with self.assertRaises(ValueError):
                self.ws.request({**frame, "tick": tick})

    def test_single_picosecond_round_trips_as_decimal_milliseconds(self):
        docs = self.ws.docs("timeout")
        docs["scene"] = docs["scene"].replace("p0: 4", "p0: 0.000000001")
        edited = self.write(self.parse(docs))
        self.assertIn("0.000000001", edited["scene"])
        self.assertEqual(self.describe_and_validate(edited), self.describe_and_validate(docs))

    def test_paired_witness_distinguishes_one_picosecond_before_six_hours(self):
        key = six_hour_timeout(self.ws)
        result = self.ws.request({"action": "paired_failure", "id": key, "name": "availability"})
        self.assertEqual(result["event"]["root"], 7)
        self.assertEqual(result["event"]["target"], "orders.write")

    def test_paired_witness_is_the_only_failed_retry_in_the_window(self):
        # Both first attempts time out. The proposal retries at 10 ms,
        # during the second slowdown. The baseline retries after it ends.
        baseline = self.ws.docs("timeout")["scene"].replace(
            "pool: {size: 64}", "pool: {size: 64}\n        retry: {max_attempts: 2}"
        )
        docs = {
            "scene": baseline.replace("timeout_ms: 10", "timeout_ms: 5"),
            "scenarios": """scenarios:
  - name: retry
    duration: 20ms
    workload:
      - {id: one, journey: api.submit, rps: 1000, start: 5ms, duration: 1ms, timeout_ms: 30}
    journeys:
      - entry: api.submit
        calls: [{id: submit, target: orders.write}]
    events:
      - {target: orders, at: 5ms, duration: 1ms, extra_ms: 8}
      - {target: orders, at: 10ms, duration: 1ms, extra_ms: 3}
""",
            "invariants": """invariants:
  - {name: availability, target: orders.write, metric: failures, max: 0, window: 10ms}
""",
        }
        key = self.ws.model(
            {
                "name": "Earlier retry",
                "docs": docs,
                "scenario": "retry",
                "replicas": [],
                "baseline_scene": baseline,
            }
        )["id"]
        event = self.ws.request({"action": "paired_failure", "id": key, "name": "availability"})[
            "event"
        ]
        self.assertIsNotNone(event)
        self.assertEqual(
            (event["target"], event["kind"], event["tick_ms"]), ("orders.write", "timeout", 15)
        )
        trace = self.ws.follow(self.ws.runs[key], event)
        (retry,) = [row for row in trace["events"] if row["kind"] == "retry"]
        self.assertEqual(retry["tick_ms"], 10)
        self.assertEqual(retry["logical_operation"], event["logical_operation"])

    def test_examples_keep_replica_axes_scenarios_and_checks(self):
        for name in self.ws.examples:
            with self.subTest(name=name):
                docs = self.ws.docs(name)
                expected = self.describe_and_validate(docs)
                tree = self.parse(docs)
                edited = self.write(tree)
                self.assertEqual(self.describe_and_validate(edited), expected)
                self.assertEqual(self.parse(edited), tree)

    def test_pinning_freezes_the_selected_axis_by_identity(self):
        docs = self.ws.docs("black-friday")
        (axis,) = self.ws.model({"docs": docs, "describe": True})["axes"]
        self.assertEqual(axis["name"], "search")
        tree = self.parse(docs)
        actor = next(a for a in tree["scene"]["actors"] if a["name"] == "search")
        actor["name"] = "finder"
        edited = self.write(tree)
        pin = {"action": "pin", "docs": edited, "axes": {axis["actor_id"]: "15"}}
        frozen = self.parse({**docs, "scene": self.ws.request(pin)["scene"]})
        selected = next(a for a in frozen["scene"]["actors"] if a["name"] == "finder")
        self.assertEqual(selected["replicas"], "15")
        self.assertIsInstance(actor["replicas"], dict)
        with self.assertRaisesRegex(ValueError, "replica count"):
            self.ws.request({**pin, "axes": {axis["actor_id"]: "0"}})

    def test_rerun_keeps_the_original_calibration_scene(self):
        docs = self.ws.docs("calibration")
        args = {
            "action": "model",
            "docs": docs,
            "scenario": "slowdown",
            "name": "Original",
            "baseline_scene": docs["scene"],
            "replicas": [],
        }
        source = self.ws.request(args)["id"]
        opened = self.ws.request({"action": "open", "id": source})
        baseline = opened["baseline_scene"]
        self.assertEqual(baseline, docs["scene"])
        changed = baseline.replace("workers: 240", "workers: 320")
        self.assertNotEqual(changed, baseline)
        candidate = {**docs, "scene": changed}
        edited = {**args, "name": "More workers", "docs": candidate, "baseline_scene": baseline}
        self.ws.request({**edited, "validate": True})
        new = self.ws.request(edited)["id"]
        reopened = self.ws.request({"action": "open", "id": new})
        self.assertEqual(reopened["docs"]["scene"], changed)
        self.assertEqual(reopened["baseline_scene"], baseline)
        diff = self.ws.request({"action": "compare", "before": source, "id": new})
        self.assertTrue(diff["same_fit"])

        # A browser can supply baseline text, never a path for RLab to read.
        path = str(PROJECT / "examples/calibration/scene.yaml")
        with self.assertRaises(ValueError):
            self.ws.request({**edited, "validate": True, "baseline_scene": path})
        mismatched = baseline.replace("api", "other")
        with self.assertRaisesRegex(ValueError, "baseline_scene"):
            self.ws.request({**edited, "validate": True, "baseline_scene": mismatched})

    def test_unfit_baseline_explains_why_there_is_no_recording(self):
        docs = self.ws.docs("calibration")
        # A parent completing in 79 ms cannot contain an 80 ms child.
        docs["scene"] = docs["scene"].replace("0: 100", "0: 79")
        runs = len(self.ws.runs)
        with self.assertRaisesRegex(ValueError, "mandatory dependencies"):
            self.ws.model({"docs": docs, "name": "Unfit", "scenario": "steady", "replicas": []})
        self.assertEqual(len(self.ws.runs), runs)

    def test_arbitrary_percentiles_and_threshold_types(self):
        docs = {
            "scene": """actors:
  - id: actor_on
    name: on
    workers: 4
    routes:
      - id: '1e4'
        endpoint_name: '1e4'
        protocol: http1
        latency_ms: {p89: 15.125, p99.1234: 18.123456789, p100: 20}
    connections:
      - target: 010
        protocol: http1
        timeout_ms: 80
        propagate_deadline: TRUE
        network_ms: {points: [{percentile: p100, value: 1}]}
        retry: {max_attempts: 2, initial_delay_ms: 1, max_delay_ms: 3}
        pool: {size: 4}
  - id: actor_010
    name: 010
    workers: 2
    routes: [{id: route_yes, endpoint_name: yes, protocol: http1, latency_ms: {p0: 2, p100: 2}}]
""",
            "scenarios": """scenarios:
  - name: 2026-01-01
    duration: 1s
    workload:
      - id: traffic
        journey: on.1e4
        rps: {window: 1s, points: [{percentile: p100, value: 1}]}
    journeys:
      - entry: on.1e4
        calls: [{id: 'true', target: 010.yes}, {id: 'then', after: ['true'], target: 010.yes}]
""",
            "invariants": """invariants:
  - {name: '123', target: on.1e4, metric: failures, window: 1s, max: 0}
  - {name: '0o7', target: on.1e4, metric: latency, window: 1s, max: 60ms, percentile: 98}
""",
        }
        self.describe_and_validate(docs)
        tree = self.parse(docs)
        service, upstream = tree["scene"]["actors"]
        self.assertEqual([service["name"], upstream["name"]], ["on", "010"])
        self.assertEqual(service["connections"][0]["propagate_deadline"], "true")
        scenario = tree["scenarios"]["scenarios"][0]
        self.assertEqual(scenario["name"], "2026-01-01")
        self.assertEqual(service["routes"][0]["latency_ms"]["p99.1234"], "18.123456789")
        self.assertEqual(scenario["journeys"][0]["calls"][1]["after"], ["true"])
        first, second = tree["invariants"]["invariants"]
        self.assertEqual([first["max"], second["max"], second["percentile"]], ["0", "60ms", "98"])
        service["connections"][0]["propagate_deadline"] = "false"
        edited = self.write(tree)
        compact = write(tree, self.ws.schema, compact=True)
        self.assertEqual(self.parse(compact), tree)
        self.assertIn("18.123456789", compact["scene"])
        self.assertEqual(self.describe_and_validate(compact), self.describe_and_validate(edited))

    def test_edit_last_percentile_at_route_limit(self):
        def route(i):
            return {
                "id": f"r{i}",
                "endpoint_name": f"get{i}",
                "protocol": "http1",
                "latency_ms": {f"p{p}": p for p in (50, 89, 99, 100)},
            }

        actors = [
            {
                "id": f"a{i}",
                "name": f"api{i}",
                "workers": 2,
                "routes": [route(j) for j in range(16)],
            }
            for i in range(256)
        ]
        docs = {
            "scene": json.dumps({"actors": actors}),
            "scenarios": "scenarios: []",
            "invariants": "invariants: []",
        }
        tree = self.parse(docs)
        tree["scene"]["actors"][255]["routes"][15]["latency_ms"]["p100"] = "200"
        changed = write(tree, self.ws.schema, compact=True)
        actors[-1]["routes"][-1]["latency_ms"]["p100"] = 200
        self.assertEqual(json.loads(changed["scene"]), {"actors": actors})

    def test_form_editor_rejects_ambiguous_values_and_unsupported_yaml(self):
        docs = {
            "scene": "actors: []",
            "scenarios": "scenarios: []",
            "invariants": "invariants: []",
        }
        cases = [
            (r'{"actors":[{"name":"app","\u006eame":"other"}]}', "Duplicate key"),
            ('{"actors":' + "[" * 20 + "]" * 20 + "}", "deeply nested"),
            ('{"actors":' + "[" * 2000 + "]" * 2000 + "}", "deeply nested"),
            ('{"actors":[{"workers":true}]}', "workers must be integer"),
            ('{"actors":[{"workers":1.0}]}', "workers must be integer"),
            ('{"actors":[{"workers":18446744073709551616}]}', "workers must be integer"),
            (r'{"actors":[{"name":"\uD800"}]}', "surrogates"),
            ("actors: [{name: app, 'name': other}]", "Duplicate key"),
            ("actors: [!!map {name: app}]", "tags"),
            ("actors: [&a {}, *a]", "anchors"),
            ("actors: [*a]", "aliases"),
            ("actors: []\n---\nactors: []", "single document"),
            ("actors: " + "[" * 20 + "]" * 20, "deeply nested"),
            ("actors: [true]", "mapping"),
            ("actors: [{42: off}]", "keys must be strings"),
            ("actors: [{type: other}]", "type"),
            ("actors: [{__proto__: {}}]", "Unknown field"),
            ("actors: [{name: 1e4}]", "name must be text"),
            ("actors: [{name: null}]", "name must be text"),
            (r'actors: [{name: "\uD800"}]', "surrogates"),
            ("actors: [{workers: '10'}]", "workers must be integer"),
            ("actors: [{workers: true}]", "workers must be integer"),
            ("actors: [{workers: 010}]", "workers must be integer"),
            ("actors: [{workers: 1_000}]", "workers must be integer"),
            ("actors: [{connections: [{propagate_deadline: yes}]}]", "boolean"),
        ]
        for scene, message in cases:
            with self.subTest(scene=scene), self.assertRaisesRegex(ValueError, message):
                self.parse({**docs, "scene": scene})
        self.assertEqual(self.parse(docs)["scene"], {"actors": []})

    def test_drafts_keep_blanks_but_reject_unsafe_numbers(self):
        actor = {"workers": ""}
        tree = {"scene": {"actors": [actor]}, "scenarios": {}, "invariants": {}}
        self.assertEqual(self.parse(self.write(tree)), tree)
        for value in [True, 123, "010", "1.5", "-1", "18446744073709551616"]:
            actor["workers"] = value
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "workers"):
                self.write(tree)


def workspace(folder):
    ws = Workspace(PROJECT / "target/release/rlab", Path(folder), PROJECT / "examples")
    for fixed in (False, True):
        ws.model(orders(fixed))
    return ws


class WorkspaceTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.temp.cleanup)
        cls.ws = workspace(cls.temp.name)

    def test_cancel_only_this_job(self):
        count = len(self.ws.runs)
        ticket = "local-test"
        data = {
            "action": "model",
            "ticket": ticket,
            "name": "candidate",
            "docs": self.ws.docs("dinner-rush"),
            "scenario": "dinner",
            "replicas": [],
        }
        with ThreadPoolExecutor(max_workers=1) as pool:
            result = pool.submit(self.ws.request, data)
            for _ in range(200):
                if self.ws.request({"action": "progress", "ticket": ticket})["running"]:
                    break
                time.sleep(0.01)
            self.assertFalse(self.ws.request({"action": "cancel", "ticket": "another"})["running"])
            self.assertTrue(self.ws.request({"action": "cancel", "ticket": ticket})["cancelling"])
            with self.assertRaisesRegex(ValueError, "cancelled"):
                result.result(timeout=5)
        self.assertEqual(len(self.ws.runs), count)
        self.assertEqual(len(list(Path(self.temp.name).glob("*.rlab"))), count)

    def test_http_and_postgres_share_workers_but_keep_their_own_pool(self):
        # Both calls start immediately. At 1,000/s a 2 ms response needs two
        # outstanding requests per connection. Only one protocol uses SQL sessions.
        docs = mixed()
        key = self.ws.model({"docs": docs, "scenario": "load", "name": "Mixed", "replicas": []})[
            "id"
        ]
        data = self.ws.request({"action": "motion", "id": key})
        self.assertEqual(
            {e["protocol"]: sum(e["grants"]) for e in data["edges"]},
            {"http1": 10, "postgres_simple": 10},
        )
        frame = self.ws.frame(key, 4, "mix")
        self.assertEqual((frame["busy"], frame["open"]), (4, 2))
        self.assertEqual(
            {c["protocol"]: c["active"] for c in frame["clients"]},
            {"http1": 2, "postgres_simple": 2},
        )

    def test_owner_view_and_paired_counts(self):
        # A single 2 ms lease carries exactly half of the 1,000/s
        # peak. The slower shoulders (120 and 240/s) need no overlap.
        frame = self.ws.frame(0, 2010, "Ledger")
        (owner,) = frame["clients"]
        self.assertEqual(owner["name"], "Payments")
        self.assertEqual(owner["protocol"], "postgres_simple")
        self.assertEqual(owner["outstanding"], [{"Ledger-0": 1}])
        self.assertEqual(frame["open"], 1)
        result = self.ws.contents(0)["report"]
        self.assertEqual(result["requests"], 1720)
        self.assertEqual(result["failed_requests"], 500)
        self.assertEqual(result["paired"]["checks"][0]["status"], "regression")
        self.assertEqual(self.ws.contents(1)["report"]["failed_requests"], 0)
        delta = self.ws.request({"id": 1, "action": "compare", "before": 0})
        self.assertTrue(delta["matched"])
        self.assertEqual(delta["failed_requests"], {"before": 500, "after": 0, "delta": -500})

    def test_replay_changes_only_the_selected_run(self):
        origin = self.ws.contents(0)
        study = origin["report"]["calibration"]
        self.assertEqual({r["pattern"] for r in study["runs"]}, {"steady", "random", "bursty"})
        witness = next(r for r in study["runs"] if r["pattern"] == "bursty")
        replay = {"action": "replay", "id": 0, "run_id": witness["id"], "ticket": "replay"}
        key = self.ws.request(replay)["id"]
        changed = self.ws.contents(key)
        self.assertEqual(changed["baseline_scene"], origin["baseline_scene"])
        self.assertEqual(changed["report"]["failed_requests"], witness["failed_requests"])
        self.assertEqual(self.ws.request(replay)["id"], key)
        self.assertEqual(
            self.ws.request(
                {**replay, "id": key, "run_id": study["runs"][study["selected_run"]]["id"]}
            )["id"],
            0,
        )
        with self.assertRaisesRegex(ValueError, "executed run"):
            self.ws.request({**replay, "run_id": "missing"})

    def test_no_paths_from_browser(self):
        with self.assertRaises((ValueError, KeyError)):
            self.ws.request({"action": "example", "name": "../scene"})
        with self.assertRaises(ValueError):
            self.ws.request({"action": "recording.open", "id": 0, "path": "new.rlab"})
        with self.assertRaises(ValueError):
            self.ws.request({"action": "open", "id": -1})
        docs = self.ws.docs("black-friday")
        docs["scene"] = str(PROJECT / "examples/black-friday/scene.yaml")
        with self.assertRaises(ValueError):
            self.ws.request({"action": "model", "docs": docs, "describe": True})

    def test_exclusive_end_and_drain(self):
        end = math.ceil(self.ws.runs[1]["meta"]["end_ms"])
        self.assertGreater(end, 5000)
        base = {"action": "frame", "id": 1, "service": "Ledger"}
        self.assertEqual(self.ws.request(dict(**base, tick=end - 1))["tick"], end - 1)
        with self.assertRaises(ValueError):
            self.ws.request(dict(**base, tick=end))
