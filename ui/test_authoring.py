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


class AuthoringTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temp.cleanup)
        cls.workspace = Workspace(
            PROJECT / "target/release/rlab", Path(temp.name), PROJECT / "examples"
        )
        cls.workspace.model(
            {
                "name": "Exchange",
                "docs": cls.workspace.docs("exchange"),
                "scenario": "market_open",
                "replicas": ["nyc_lookup=3"],
            }
        )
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

    def test_build_service_and_postgres_call(self):
        self.field("Starting model").select_option("blank")
        self.click("+ Service")
        self.field("Name").fill("orders")
        # A text edit commits on blur. The toolbar must receive the first click.
        self.click("+ Postgres")
        expect(self.field("Name")).to_have_value("db")
        self.click("Connect from orders")
        self.field("Connect to").select_option(label="db")
        expect(self.field("Protocol")).to_have_value("postgres_simple")
        self.click("Add call to journey →")
        expect(self.field("Call destination")).to_have_value("db.read")
        self.click("+ Traffic")
        expect(self.field("Route or alias")).to_have_value("orders.get")
        self.click("Invariants")
        # Local work overlaps the database call, so max(2, 5) = 5 ms. At 100/s
        # there is no contention and each one-second window has 100 samples.
        for name, threshold in (("too_tight", "4ms"), ("inclusive", "5ms")):
            self.click("+ Invariant")
            self.field("Name").fill(name)
            self.field("Maximum latency").fill(threshold)
        self.click("Validate")
        expect(self.page.get_by_role("dialog")).to_contain_text("No configuration violations")
        self.click("Run simulation")
        expect(self.field("Recording")).to_have_value("1")
        report = self.workspace.contents(1)["report"]
        self.assertEqual(report["requests"], 1000)
        self.assertEqual(report["failed_requests"], 0)
        self.assertEqual(report["routes"]["db.read"]["attempts"], 1000)
        self.assertEqual(set(report["violations"]), {"user.too_tight orders.get"})
        self.assertEqual(report["violations"]["user.too_tight orders.get"]["occurrences"], 10)

    def exported(self):
        with self.page.expect_download() as download:
            self.click("Export model ↓")
        return json.loads(download.value.path().read_text())

    def test_measured_scenario_keeps_the_original_deployment_across_export_and_run(self):
        self.field("Starting model").select_option("calibration")
        self.field("Select actor").select_option(label="api")
        self.page.locator("[data-op=open][data-k=routes]").click()
        expect(self.field("Timing input")).to_have_value("measured_response")
        expect(self.field("Server time (ms)")).to_have_value("100")
        self.field("Timing input").select_option("local_work")
        expect(self.field("Local work (ms)")).to_have_value("")
        self.click("Undo")
        expect(self.field("Server time (ms)")).to_have_value("100")
        self.click("Source")
        baseline = self.field("scene").input_value()
        self.click("Pin as baseline")
        self.click("Scene")
        self.field("Workers per replica").fill("300")
        self.click("Scenarios")
        expect(self.field("Calibration baseline")).to_have_value("steady")
        pack = self.exported()
        self.assertEqual(pack["baseline_scene"], baseline)
        proposed = yaml.safe_load(pack["docs"]["scene"])["actors"][0]
        self.assertEqual(proposed["workers"], 300)
        self.assertEqual(proposed["routes"][0]["latency_ms"], 100)
        self.assertNotIn("local_work_ms", proposed["routes"][0])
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
        self.assertEqual(result["report"]["calibration"]["baseline"], "steady")
        self.assertEqual(yaml.safe_load(result["docs"]["scene"])["actors"][0]["workers"], 300)
        self.click("Build")
        self.assertEqual(self.exported()["baseline_scene"], baseline)

    def rules(self, key="min"):
        docs = self.exported()["docs"]
        rows = yaml.safe_load(docs["invariants"])["invariants"]
        return {r["target"]: r.get(key) for r in rows}

    def test_bulk_edit_matches_all_pages_and_undo(self):
        self.click("Invariants")
        self.field("Filter invariants").fill("nyc_")
        self.click("Next results")
        self.click("Edit matches")
        modal = self.page.get_by_role("dialog")
        # Every market has 24 services with eight targets per service.
        self.field("Property").select_option(label="Minimum samples")
        self.field("New value").fill("0")
        self.click("Change 192 rules")
        expect(modal).to_contain_text("positive whole number")
        self.field("New value").fill("1")
        self.click("Change 192 rules")
        expect(modal).not_to_be_visible()
        samples = self.rules("min_samples")
        self.assertEqual(sum(v == 1 for v in samples.values()), 24 * 8)
        self.click("Undo")
        self.assertEqual(self.rules("min_samples"), dict.fromkeys(samples))

        self.click("Edit matches")
        self.field("Property").select_option(label="Minimum success rate")
        self.field("New value").fill("101%")
        self.click("Change 192 rules")
        expect(modal).to_contain_text("percentage")
        self.field("New value").fill("100%")
        expect(modal).to_contain_text("192 matched")
        self.click("Change 192 rules")
        expect(modal).not_to_be_visible()
        edited = self.rules()
        self.assertEqual(len(edited), 14 * 24 * 8)
        self.assertEqual(sum(v == "100%" for v in edited.values()), 24 * 8)
        for target, rate in edited.items():
            self.assertEqual(rate, "100%" if target.startswith("nyc_") else "99.9%", target)
        self.click("Undo")
        self.assertEqual(self.rules(), dict.fromkeys(edited, "99.9%"))
        self.click("Redo")
        self.assertEqual(self.rules(), edited)


if __name__ == "__main__":
    unittest.main()
