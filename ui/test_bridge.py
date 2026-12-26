"""Cross-check the workspace against the store example's independent predictions."""

import json
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from bridge import PROJECT, Workspace
from documents import parse, write


class TimingInputTest(unittest.TestCase):
    def test_edit_preserves_measured_latency_and_calibration(self):
        # A model edit must not turn a measured duration into local work.
        docs = {
            "scene": """actors:
  - type: service
    name: api
    workers: 4
    routes:
      - endpoint_name: get
        protocol: http1
        latency_ms: {boundary: server, p50: 2, p99.99: 9, interpolation: power}
      - endpoint_name: post
        protocol: http1
        local_work_ms: 2
  - type: postgres
    name: store
    workers: 4
    max_connections: 20
    operations:
      - operation_name: read
        protocol: postgres_simple
        latency_ms: {boundary: handler, histogram: [{value: 1, count: 9007199254740993}]}
""",
            "scenarios": """calibration:
  baseline: load
  seeds: [18446744073709551615]
  lead_percent: [10, 90]
  correlation: [independent, aligned]
scenarios:
  - name: load
    duration: 1s
    workload: [{journey: api.get, rps: 10}]
""",
            "invariants": "invariants: []",
        }
        tree = parse(docs)
        tree["scene"]["actors"][0]["workers"] = "8"
        self.assertEqual(parse(write(tree)), tree)
        compact = write(tree, compact=True)
        api, store = json.loads(compact["scene"])["actors"]
        self.assertEqual(api["routes"][0]["latency_ms"]["p99.99"], 9)
        self.assertEqual(api["routes"][1]["local_work_ms"], 2)
        measured = store["operations"][0]["latency_ms"]
        self.assertEqual(measured["histogram"][0]["count"], 9007199254740993)
        self.assertEqual(json.loads(compact["scenarios"])["calibration"]["seeds"], [2**64 - 1])

    def test_retired_inputs_require_an_explicit_edit(self):
        docs = {"scene": "actors: []", "scenarios": "scenarios: []", "invariants": "invariants: []"}
        cases = [
            ("scene", "schema_version: 2\nactors: []", "schema_version"),
            ("scenarios", "schema_version: 2\nscenarios: []", "schema_version"),
            (
                "scenarios",
                "scenarios: [{journeys: [{calls: [{start_after_ms: 1}]}]}]",
                "start_after_ms",
            ),
            ("scene", "actors: [{routes: [{latency_ms: {p99_typo: 1}}]}]", "p99_typo"),
        ]
        for key, text, field in cases:
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, field):
                parse({**docs, key: text})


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

    def test_examples_keep_replica_axes_scenarios_and_checks(self):
        for name in self.ws.examples:
            with self.subTest(name=name):
                docs = self.ws.docs(name)
                expected = self.describe_and_validate(docs)
                tree = self.parse(docs)
                edited = self.write(tree)
                self.assertEqual(self.describe_and_validate(edited), expected)
                self.assertEqual(self.parse(edited), tree)

    def test_rerun_keeps_the_original_calibration_scene(self):
        docs = self.ws.docs("calibration")
        args = {
            "action": "model",
            "docs": docs,
            "scenario": "slowdown",
            "name": "Original",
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
        mismatched = baseline.replace("latency_ms: 100", "latency_ms: 90")
        with self.assertRaisesRegex(ValueError, "baseline_scene"):
            self.ws.request({**edited, "validate": True, "baseline_scene": mismatched})

    def test_unfit_baseline_explains_why_there_is_no_recording(self):
        docs = self.ws.docs("calibration")
        # A parent completing in 79 ms cannot contain an 80 ms child.
        docs["scene"] = docs["scene"].replace("latency_ms: 100", "latency_ms: 79")
        runs = len(self.ws.runs)
        with self.assertRaisesRegex(ValueError, "80ms.*79ms"):
            self.ws.model({"docs": docs, "name": "Unfit", "scenario": "steady", "replicas": []})
        self.assertEqual(len(self.ws.runs), runs)

    def test_exact_seed_string_names_and_threshold_types(self):
        docs = {
            "scene": """actors:
  - type: service
    name: on
    workers: 4
    routes:
      - endpoint_name: '1e4'
        protocol: http1
        local_work_ms:
          interpolation: linear
          points: [{percentile: p0, value: 1}, {percentile: p100, value: 2}]
    connections:
      - target: 010
        protocol: http1
        timeout_ms: 80
        propagate_deadline: TRUE
        network_ms: {points: [{percentile: p100, value: 1}]}
        retry: {max_attempts: 2, initial_delay_ms: 1, max_delay_ms: 3}
        pool: {size: 4}
  - type: service
    name: 010
    workers: 2
    routes: [{endpoint_name: yes, protocol: http1, local_work_ms: 2}]
""",
            "scenarios": """scenarios:
  - name: 2026-01-01
    seed: 18446744073709551615
    duration: 1s
    workload:
      - journey: on.1e4
        rps: {window: 1s, points: [{percentile: p100, value: 1}]}
    journeys:
      - entry: on.1e4
        calls: [{id: 'true', target: 010.yes}, {after: ['true'], target: 010.yes}]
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
        self.assertEqual(scenario["seed"], "18446744073709551615")
        self.assertEqual(scenario["journeys"][0]["calls"][1]["after"], ["true"])
        first, second = tree["invariants"]["invariants"]
        self.assertEqual([first["max"], second["max"], second["percentile"]], ["0", "60ms", "98"])
        service["connections"][0]["propagate_deadline"] = "false"
        edited = self.write(tree)
        compact = write(tree, compact=True)
        self.assertEqual(self.parse(compact), tree)
        self.assertEqual(json.loads(compact["scenarios"])["scenarios"][0]["seed"], 2**64 - 1)
        self.assertEqual(self.describe_and_validate(compact), self.describe_and_validate(edited))
        run = self.ws.model(
            {"docs": edited, "name": "edge", "scenario": "2026-01-01", "replicas": []}
        )
        recorded = self.ws.contents(run["id"])
        self.assertEqual(recorded["seed"], "18446744073709551615")
        self.assertEqual(self.parse(recorded["docs"]), tree)
        self.assertNotIn("baseline_scene", recorded)

    def test_edit_last_local_work_at_route_limit(self):
        # 256 services × 16 routes with four points exceed 100,000 YAML nodes.
        def route(i):
            return {
                "endpoint_name": f"get{i}",
                "protocol": "http1",
                "local_work_ms": {
                    "points": [{"percentile": f"p{p}", "value": p} for p in (50, 95, 99, 100)]
                },
            }

        actors = [
            {
                "name": f"api{i}",
                "type": "service",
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
        tree["scene"]["actors"][255]["routes"][15]["local_work_ms"]["points"][3]["value"] = "200"
        changed = write(tree, compact=True)
        actors[-1]["routes"][-1]["local_work_ms"]["points"][-1]["value"] = 200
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
            ('{"actors":[{"workers":true}]}', "workers must be an unsigned"),
            ('{"actors":[{"workers":1.0}]}', "workers must be an unsigned"),
            ('{"actors":[{"workers":18446744073709551616}]}', "workers must be an unsigned"),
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
            ("actors: [{workers: '10'}]", "workers must be an unsigned"),
            ("actors: [{workers: true}]", "workers must be an unsigned"),
            ("actors: [{workers: 010}]", "workers must be an unsigned"),
            ("actors: [{workers: 1_000}]", "workers must be an unsigned"),
            ("actors: [{connections: [{propagate_deadline: yes}]}]", "true or false"),
        ]
        for scene, message in cases:
            with self.subTest(scene=scene), self.assertRaisesRegex(ValueError, message):
                self.parse({**docs, "scene": scene})
        self.assertEqual(self.parse(docs)["scene"], {"actors": []})

    def test_drafts_keep_blanks_but_reject_unsafe_numbers(self):
        scenario = {"seed": ""}
        tree = {"scene": {}, "scenarios": {"scenarios": [scenario]}, "invariants": {}}
        self.assertEqual(self.parse(self.write(tree)), tree)
        for value in [True, 123, "010", "1.5", "-1", "18446744073709551616"]:
            scenario["seed"] = value
            with self.subTest(value=value), self.assertRaisesRegex(ValueError, "seed"):
                self.write(tree)


def workspace(folder):
    ws = Workspace(PROJECT / "target/release/rlab", Path(folder), PROJECT / "examples")
    for replicas in [12, 15]:
        ws.model(
            {
                "name": f"Search × {replicas}",
                "docs": ws.docs("black-friday"),
                "scenario": "sale",
                "replicas": [f"search={replicas}"],
            }
        )
    return ws


class WorkspaceTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.temp.cleanup)
        cls.ws = workspace(cls.temp.name)

    def test_cancel_only_this_job(self):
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
        self.assertEqual(len(self.ws.runs), 2)
        self.assertEqual(len(list(Path(self.temp.name).glob("*.rlab"))), 2)

    def test_saturated_then_refused(self):
        full, refused = [self.ws.frame(1, t, "catalog") for t in (1014, 1015)]
        self.assertEqual((full["open"], full["refused"]), (400, 0))
        self.assertEqual((refused["open"], refused["refused"]), (400, 4))
        self.assertEqual(
            [(c["name"], c["busy"] + c["idle"]) for c in refused["clients"]],
            [("search", 300), ("checkout", 100)],
        )
        self.assertEqual(refused["busy"], 196)
        self.assertEqual(self.ws.runs[1]["code"], 1)

    def test_control_and_candidate(self):
        delta = self.ws.request({"id": 1, "action": "compare", "before": 0})
        self.assertTrue(delta["same_rules"] and delta["same_workload"])
        self.assertEqual(delta["failed_requests"], {"before": 0, "after": 3000, "delta": 3000})
        self.assertEqual(
            self.ws.contents(1)["report"]["routes"]["checkout.quote"]["attempts"], 24000
        )
        self.assertEqual(self.ws.contents(0)["report"]["failed_requests"], 0)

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
        end = self.ws.runs[1]["meta"]["end_ms"]
        self.assertGreater(end, 6000)
        base = {"action": "frame", "id": 1, "service": "catalog"}
        self.assertEqual(self.ws.request(dict(**base, tick=end - 1))["tick"], end - 1)
        with self.assertRaises(ValueError):
            self.ws.request(dict(**base, tick=end))
