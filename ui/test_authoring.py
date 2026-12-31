"""Drive scene construction and cross-page edits through the compiled Studio."""

import json
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path

import yaml
from playwright.sync_api import expect, sync_playwright

from bridge import PROJECT, Handler, Workspace
from test_support import orders


class AuthoringTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.workspace = Workspace(
            PROJECT / "target/release/rlab", Path(temp.name), PROJECT / "examples"
        )
        cls.workspace.model(orders())
        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        # Finish graph reads before the temporary recordings are removed.
        server.daemon_threads = False
        cls.addClassCleanup(server.server_close)
        server.workspace = cls.workspace
        threading.Thread(target=server.serve_forever, daemon=True).start()
        cls.addClassCleanup(server.shutdown)
        cls.url = f"http://127.0.0.1:{server.server_port}/"
        playwright = sync_playwright().start()
        cls.addClassCleanup(playwright.stop)
        cls.browser = playwright.chromium.launch()
        cls.addClassCleanup(cls.browser.close)

    def setUp(self):
        self.page = self.browser.new_page(viewport={"width": 1368, "height": 820})
        self.addCleanup(self.page.close)
        self.page.set_default_timeout(6000)
        self.errors = []
        self.page.on("pageerror", lambda error: self.errors.append(str(error)))
        self.page.goto(self.url)
        self.field("Recording").select_option("0")
        self.click("Build")

    def tearDown(self):
        self.assertEqual(self.errors, [])

    def click(self, name):
        self.page.get_by_role("button", name=name, exact=True).click()

    def field(self, name):
        return self.page.get_by_label(name, exact=True)

    def anchor(self, group, latency):
        self.page.locator(f"[data-op=open][data-k={group}]").click()
        self.page.locator("[data-op=open][data-k=latency_ms]").click()
        for rank in ("p0", "p89", "p100"):
            self.field("Add percentile").fill(rank)
            self.field("Add percentile").press("Tab")
            self.field(rank + " (ms)").fill(latency)
        self.page.locator("[data-op=parent]").click()
        self.page.locator("[data-op=parent]").click()

    def test_build_service_and_postgres_call(self):
        self.field("Starting model").select_option("blank")
        self.click("+ Service")
        self.field("Name").fill("orders")
        # A text edit commits on blur. The toolbar must receive the first click.
        self.anchor("routes", "5")
        self.click("+ Postgres")
        expect(self.field("Name")).to_have_value("db")
        self.anchor("operations", "2")
        self.click("Connect from orders")
        self.field("Connect to").select_option(label="db")
        expect(self.field("Protocol")).to_have_value("postgres_simple")
        self.click("Add call to journey →")
        expect(self.field("Call destination")).to_have_value("db.read")
        self.click("+ Traffic")
        expect(self.field("Route or alias")).to_have_value("orders.get")
        self.click("Invariants")
        # The 5 ms measured response includes the 2 ms call. At 100/s
        # there is no contention and each one-second window has 100 samples.
        for name, threshold in (("too_tight", "4ms"), ("inclusive", "5ms")):
            self.click("+ Invariant")
            self.field("Name").fill(name)
            self.field("Maximum latency").fill(threshold)
        self.click("Validate")
        expect(self.page.get_by_role("dialog")).to_contain_text("No configuration violations")
        run = len(self.workspace.runs)
        self.click("Run simulation")
        expect(self.field("Recording")).to_have_value(str(run))
        report = self.workspace.contents(run)["report"]
        self.assertEqual(report["requests"], 1000)
        self.assertEqual(report["failed_requests"], 0)
        self.assertEqual(report["routes"]["db.read"]["attempts"], 1000)
        self.assertEqual(set(report["violations"]), {"user.too_tight orders.get"})
        self.assertEqual(report["violations"]["user.too_tight orders.get"]["occurrences"], 10)

    def exported(self):
        with self.page.expect_download() as download:
            self.click("Export model ↓")
        return json.loads(download.value.path().read_text())

    def test_replica_choices_accept_every_valid_actor_id(self):
        self.field("Starting model").select_option("calibration")
        self.click("Source")
        source = self.field("scene")
        docs = yaml.safe_load(source.input_value())
        actor = next(a for a in docs["actors"] if a["name"] == "api")
        # A legal ID can also be a JavaScript property name.
        actor["id"] = "__proto__"
        actor["replicas"] = {"min": 8, "max": 18}
        source.fill(json.dumps(docs))
        self.click("Scene")
        self.field("Select actor").select_option(label="api")
        replicas = self.field("Replicas this run")
        expect(replicas).to_have_value("8")
        replicas.fill("15")
        self.click("Run…")
        expect(self.field("api replicas")).to_have_value("15")
        self.click("Back to model")
        self.assertEqual(self.exported()["axes"]["__proto__"], "15")

    def test_active_scenario_survives_engine_sorting_and_source_reordering(self):
        # The file declares steady first, while slowdown sorts first in Rust.
        self.field("Starting model").select_option("calibration")
        self.click("Scenarios")
        self.field("Scenario").select_option(label="slowdown")
        self.click("Validate")
        expect(self.field("Run scenario")).to_have_value("slowdown")
        self.click("Back to model")
        self.click("Source")
        text = self.field("scenarios")
        doc = yaml.safe_load(text.input_value())
        doc["scenarios"].reverse()
        text.fill(json.dumps(doc))
        self.click("Scenarios")
        expect(self.field("Scenario").locator("option:checked")).to_have_text("slowdown")
        self.click("Run…")
        expect(self.field("Run scenario")).to_have_value("slowdown")
        run = len(self.workspace.runs)
        self.click("Run simulation")
        expect(self.field("Recording")).to_have_value(str(run))
        result = self.workspace.contents(run)["report"]
        self.assertEqual(result["scenario"], "slowdown")
        self.assertGreater(result["failed_requests"], 0)

    def test_removed_scenario_needs_a_new_selection(self):
        self.field("Starting model").select_option("calibration")
        self.click("Scenarios")
        self.field("Scenario").select_option(label="slowdown")
        self.click("Source")
        text = self.field("scenarios")
        text.fill(text.input_value().replace("slowdown", "incident"))
        self.click("Scene")
        self.click("Run…")
        expect(self.field("Run scenario")).to_have_value("")
        expect(self.page.get_by_role("dialog")).to_contain_text("Select a scenario.")
        self.field("Run scenario").select_option("incident")
        expect(self.page.get_by_role("dialog")).to_contain_text("No configuration violations")

    def test_measured_scenario_keeps_the_original_deployment_across_export_and_run(self):
        self.field("Starting model").select_option("calibration")
        self.field("Select actor").select_option(label="api")
        self.page.locator("[data-op=open][data-k=routes]").click()
        self.page.locator("[data-op=open][data-k=latency_ms]").click()
        expect(self.field("p100 (ms)")).to_have_value("100")
        self.field("p100 (ms)").fill("101.999")
        self.field("p100 (ms)").press("Tab")
        self.click("Undo")
        expect(self.field("p100 (ms)")).to_have_value("100")
        self.click("Source")
        baseline = self.field("scene").input_value()
        self.click("Pin as baseline")
        self.click("Scene")
        self.field("Workers per replica").fill("300")

        pack = self.exported()
        self.assertEqual(pack["baseline_scene"], baseline)
        proposed = yaml.safe_load(pack["docs"]["scene"])["actors"][0]
        self.assertEqual(proposed["workers"], 300)
        self.assertEqual(proposed["routes"][0]["latency_ms"], {"p0": 100, "p100": 100})
        self.field("Starting model").select_option("blank")
        self.assertNotIn("baseline_scene", self.exported())
        with self.page.expect_file_chooser() as picker:
            self.field("Starting model").select_option("open")
        picker.value.set_files(
            {
                "name": "fit.json",
                "mimeType": "application/json",
                "buffer": json.dumps(pack).encode(),
            }
        )
        expect(self.field("Workers per replica")).to_have_value("300")
        self.click("Source")
        self.click("baseline_scene.yaml")
        expect(self.field("baseline_scene")).to_have_value(baseline)
        self.click("Unpin baseline")
        self.assertNotIn("baseline_scene", self.exported())
        self.click("Undo")
        self.click("Validate")
        self.field("Run scenario").select_option("slowdown")
        expect(self.page.get_by_role("dialog")).to_contain_text("No configuration violations")
        run = len(self.workspace.runs)
        self.click("Run simulation")
        expect(self.field("Recording")).to_have_value(str(run))
        result = self.workspace.contents(run)
        self.assertEqual(result["baseline_scene"], baseline)
        self.assertIn("paired", result["report"])
        self.assertEqual(yaml.safe_load(result["docs"]["scene"])["actors"][0]["workers"], 300)
        self.click("Build")
        self.assertEqual(self.exported()["baseline_scene"], baseline)

    def test_bulk_edit_matches_all_pages_and_undo(self):
        self.click("Source")
        self.click("invariants.yaml")
        rules = [
            {
                "name": "volume" + str(i),
                "target": "Orders.submit",
                "metric": "success_rate",
                "window": "1s",
                "min": "99%",
            }
            for i in range(120)
        ]
        self.field("invariants").fill(json.dumps({"invariants": rules}))
        self.click("Invariants")
        self.field("Filter invariants").fill("volume")
        self.click("Next results")
        self.click("Edit matches")
        modal = self.page.get_by_role("dialog")
        self.field("Property").select_option(label="Minimum samples")
        self.field("New value").fill("0")
        self.click("Change 120 rules")
        expect(modal).to_contain_text("min_samples")
        self.field("New value").fill("5")
        self.click("Change 120 rules")
        expect(modal).not_to_be_visible()

        def edited():
            result = self.exported()["docs"]["invariants"]
            return yaml.safe_load(result)["invariants"]

        self.assertEqual(edited(), [{**r, "min_samples": 5} for r in rules])
        self.click("Undo")
        self.assertEqual(edited(), rules)
