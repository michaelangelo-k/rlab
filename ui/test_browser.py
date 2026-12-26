"""Drive the compiled Blood UI against real recordings in an isolated browser."""

import tempfile
import threading
import time
import unittest
from http.server import ThreadingHTTPServer

from playwright.sync_api import expect, sync_playwright

from bridge import PROJECT, Handler
from test_bridge import workspace


class BrowserTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.addCleanup(server.server_close)
        self.workspace = server.workspace = workspace(temp.name)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.shutdown)
        pw = sync_playwright().start()
        self.addCleanup(pw.stop)
        browser = pw.chromium.launch()
        self.addCleanup(browser.close)
        self.page = browser.new_page(viewport={"width": 1368, "height": 820})
        self.page.set_default_timeout(7000)
        self.errors = []
        self.page.on("pageerror", lambda error: self.errors.append(str(error)))
        self.url = f"http://127.0.0.1:{server.server_port}/"

    def click(self, label):
        self.page.get_by_role("button", name=label, exact=True).click()

    def field(self, label):
        return self.page.get_by_label(label, exact=True)

    def test_system_playback(self):
        p = self.page
        p.goto(self.url)
        self.click("Investigate")
        expect(p.locator("nav button")).to_have_text(["Investigate", "Explore", "Compare"])
        expect(p.locator("nav [data-value=Graph]")).to_have_count(0)
        expect(p.locator(".net-map canvas").first).to_be_visible()
        expect(p.locator("#tracks")).to_be_visible()
        play = self.field("Play simulation")
        expect(play).to_be_enabled(timeout=15000)
        self.field("Playback speed").select_option("0.1")
        play.click()
        expect(self.field("Pause simulation")).to_be_visible()
        p.keyboard.press("Space")
        expect(play).to_be_visible()
        self.field("Simulation time").press("End")
        expect(p.locator("#sim-time")).to_have_attribute(
            "aria-valuenow", p.locator("#sim-time").get_attribute("max")
        )
        self.field("Simulation time").press("Home")
        expect(p.locator("#sim-time")).to_have_attribute("aria-valuenow", "0")
        self.click("Next failure")
        expect(p.locator("#now-failed")).not_to_have_text("0")
        self.click("Pools")
        self.field("Find a service").fill("catalog")
        self.field("Find a service").press("Enter")
        expect(p.locator("[data-row=catalog]")).to_have_attribute("aria-pressed", "true")
        expect(p.locator("#net-panel")).to_contain_text("catalog")
        self.field("Simulation time").press("ArrowRight")
        expect(p.locator("#net-panel")).to_contain_text("catalog")
        self.click("Inspect state")
        expect(p.locator("#picture")).to_be_visible()
        self.assertEqual(self.errors, [])

    def test_scrub_the_cascade(self):
        p = self.page
        self.workspace.model(
            {
                "docs": self.workspace.docs("cascade"),
                "name": "Slow catalog",
                "scenario": "catalog_slowdown",
                "replicas": [],
                "details": True,
            }
        )
        p.goto(self.url)
        slider = self.field("Simulation time")
        expect(slider).to_be_visible(timeout=20000)
        self.field("Find a service").fill("yyz_catalog")
        self.field("Find a service").press("Enter")
        self.click("Next failure")
        expect(p.locator("#sim-now")).to_have_text("650 ms – 700 ms")
        expect(p.locator("#now-failed")).to_have_text("1")
        expect(p.locator("#snapshot")).to_contain_text("Failed1")
        bounds = slider.bounding_box()
        count = int(slider.get_attribute("max")) + 1
        pointer = p.mouse
        pointer.move(bounds["x"] + 14.6 * bounds["width"] / count, bounds["y"] + 8)
        pointer.down()
        expect(p.locator("#sim-now")).to_have_text("700 ms – 750 ms")
        expect(p.locator("#snapshot")).to_contain_text("Queued24")
        pointer.move(bounds["x"] + 30.4 * bounds["width"] / count, bounds["y"] + 22)
        pointer.up()
        expect(p.locator("#snapshot")).to_contain_text("Queued0")
        expect(p.locator("#now-failed")).to_have_text("0")
        self.click("Next failure")
        expect(p.locator("#sim-now")).to_have_text("650 ms – 700 ms")
        camera = p.locator("#net-fit")
        expect(camera).not_to_have_text("")
        initial = camera.inner_text()
        self.click("Zoom in")
        expect(camera).not_to_have_text(initial)
        original = camera.inner_text()
        element = p.locator(".net-map canvas").first.element_handle()
        self.click("Trace failures")
        self.field("Failure type").select_option("acquire_timeout")
        failure = p.locator("[data-loss]").filter(has_text="yyz_catalog.reserve").first
        expect(failure).to_contain_text("699 ms")
        failure.click()
        expect(p.locator("#request-info")).to_contain_text("103314", timeout=12000)
        expect(p.locator("#request-info [data-hop]")).to_have_count(7)
        expect(p.locator("#request-info [data-hop][aria-current=true]")).to_contain_text(
            "yyz_catalog"
        )
        self.click("Previous operation")
        expect(p.locator("#request-info [aria-current=true]")).to_contain_text("yyz_lookup")
        self.click("Play request")
        self.click("Pause request")
        self.field("Request time").press("Home")
        expect(p.locator("#operation-readout")).to_contain_text("678 ms")
        p.locator(".wf-row[data-operation='104708']").click()
        expect(p.locator("#operation-readout")).to_contain_text("699 ms")
        self.click("Call tree")
        expect(p.locator("#request-tree [data-hop]")).to_have_count(7)
        expect(p.locator("#request-tree [data-parent-link]")).to_have_count(6)
        p.locator("#request-tree [data-hop]").first.click()
        expect(p.locator("#request-info [aria-current=true]")).to_contain_text("yyz_web")
        self.click("Inspect state at this operation →")
        expect(p.locator("#probe")).to_contain_text("699 ms")
        self.assertGreater(p.locator(".net-map").bounding_box()["height"], 150)
        self.click("Close state inspector")
        expect(p.locator("#request-info [aria-current=true]")).to_contain_text("yyz_web")
        self.click("Close request")
        expect(camera).to_have_text(original)
        self.assertTrue(element.evaluate("e=>e.isConnected"))
        expect(p.locator("#sim-now")).to_have_text("650 ms – 700 ms")
        expect(p.locator("#snapshot")).to_contain_text("Failed1")
        expect(p.locator("#net-panel")).to_contain_text("yyz_catalog")
        self.click("Inspect state")
        expect(p.locator("#probe")).to_contain_text("699 ms")
        self.click("Trace")
        expect(p.locator(".lab .waterfall")).to_contain_text("yyz_catalog")
        self.click("Close state inspector")
        expect(p.locator("#sim-now")).to_have_text("650 ms – 700 ms")
        self.assertEqual(self.errors, [])

    def test_follow_conditional_failure(self):
        p = self.page
        self.workspace.model(
            {
                "docs": self.workspace.docs("calibration"),
                "name": "Calibrated slowdown",
                "scenario": "slowdown",
                "replicas": [],
            }
        )
        p.goto(self.url)
        trial = p.locator("#timing-trial")
        expect(trial).to_contain_text("Trial 5 of 8", timeout=12000)
        trial.click()
        dialog = p.get_by_role("dialog")
        expect(dialog).to_contain_text("Conditional vulnerability")
        expect(dialog).to_contain_text("50% lead")
        expect(dialog).to_contain_text("1,000 failed")
        self.click("Close")
        self.click("Trace failures")
        self.field("Failure type").select_option("cancelled")
        p.locator("[data-loss]").filter(has_text="data.read").first.click()
        expect(p.locator("#request-info")).to_contain_text("Trial 5 of 8")
        expect(p.locator("#hop-list [data-hop]")).to_have_count(2)
        expect(p.locator("#operation-readout")).to_contain_text("#11 ← #1")
        self.click("Close request")
        expect(trial).to_be_visible()
        self.assertEqual(self.errors, [])

    def test_graph(self):
        from study import Call, Study

        p = self.page
        self.workspace.study = Study(
            [
                Call("T_1", "0", "checkout", "catalog", "rpc", "price", 0, 237),
                Call("T_1", "0.1", "catalog", "db", "db", "read", 1, 4),
                Call("T_2", "0", "db", "checkout", "rpc", "slow", 1100, 110),
            ]
        )
        self.workspace.study.scenario = self.workspace.runs[-1]["meta"]["scenario"]
        p.goto(self.url)
        self.click("Investigate")
        self.click("Observed")
        expect(p.locator("#net-count")).to_contain_text("3 links")
        self.click("Expand graph")
        expect(p.locator(".net-side")).to_be_hidden()
        self.click("Show inspector")
        self.click("Any ≥100 ms")
        expect(p.locator("#net-count")).to_contain_text("2 / 3 links")
        self.click("Clear filters ×")
        p.locator("#net-brush").press("Home")
        expect(p.locator("#net-window")).to_contain_text("0:01")
        p.locator("#net-window").click()
        self.field("Find a service").fill("checkout")
        self.field("Find a service").press("Enter")
        expect(p.locator("#net-panel")).to_contain_text("catalog")
        self.field("Neighborhood depth").select_option("1")
        self.field("Neighborhood direction").select_option("in")
        expect(p.locator("#net-count")).to_contain_text("1 / 3 links")
        expect(p.locator(".net-row")).to_have_count(1)
        expect(p.locator(".net-fan")).to_contain_text("db")
        self.field("Neighborhood depth").select_option("0")
        self.click("Find path")
        self.field("Destination service").fill("db")
        self.field("Destination service").press("Enter")
        expect(p.locator("#net-panel")).to_contain_text("2 hops")
        self.click("Recorded paths · 1")
        p.locator("[data-chain]").click()
        p.locator("[data-chain-trace]").click()
        expect(p.locator(".sp-match")).to_have_count(2)
        expect(p.locator(".sp-link")).to_have_text("2 calls on this path")
        self.click("← Investigate")
        self.click("← Recorded paths")
        self.click("All links")
        p.locator("[data-edge]").first.click()
        expect(p.locator("#net-panel")).to_contain_text("237 ms")
        p.locator("[data-open-trace]").first.click()
        expect(p.locator(".sp-picked.sp-match")).to_contain_text("checkout")
        self.click("← Investigate")
        expect(p.locator("#net-panel")).to_contain_text("237 ms")
        self.click("Simulation")
        expect(p.locator("#net-panel")).to_contain_text("checkout")
        self.assertEqual(self.errors, [])

    def test_system_and_observed_trace(self):
        from study import Call, Study

        p = self.page
        self.workspace.study = Study(
            [
                Call("T_1", "0", "checkout", "catalog", "rpc", "price", 0, 7),
                Call("T_1", "0.1", "catalog", "db", "db", "read", 1, 4),
                Call("T_2", "0", "db", "checkout", "rpc", "slow", 1100, 110),
            ]
        )
        self.workspace.study.scenario = self.workspace.runs[-1]["meta"]["scenario"]
        p.goto(self.url)
        self.click("Investigate")
        self.click("Observed")
        expect(p.locator("#tracks")).to_contain_text("checkout")
        wave = p.locator(".main-wave .pulse")
        wave.click(position={"x": wave.bounding_box()["width"] / 120, "y": 8})
        expect(p.locator("#net-window")).to_contain_text("0:01 – 0:02")
        # The selected service stays pinned even during a quiet interval.
        expect(p.locator("[data-row=catalog] span").last).to_have_text("0")
        expect(p.locator("[data-row=db] span").last).to_have_text("1")
        expect(p.locator("[data-row=checkout] span").last).to_have_text("1")
        p.locator("#net-window").click()
        expect(p.locator("[data-row=catalog] span").last).to_have_text("7 ms")
        self.field("Find a service").fill("unknown-name")
        expect(p.locator("#lanes")).to_have_text("No matching services")
        self.field("Find a service").fill("catalog")
        expect(p.locator(".signal")).to_have_count(1)
        p.locator(".signal").click(position={"x": 40, "y": 15})
        p.locator(".service-traces").click()
        p.locator("dialog > div button").first.click()
        expect(p.locator("#page")).to_contain_text("T_1")
        p.locator("[data-do=system]").first.click()
        expect(p.locator("#net-panel")).to_contain_text("catalog")
        self.click("Simulation")
        expect(p.locator("#tracks")).to_contain_text("catalog")
        self.assertEqual(self.errors, [])

    def test_grouped_events_and_billion_preview(self):
        page, click = self.page, self.click
        page.goto(self.url)
        el = page.locator
        slider = el("#sim-time")
        expect(slider).to_be_visible(timeout=15000)
        bounds = slider.bounding_box()
        count = int(slider.get_attribute("max")) + 1
        index = int(slider.input_value())
        page.mouse.click(
            bounds["x"] + (index + 0.5) * bounds["width"] / count,
            bounds["y"] + bounds["height"] * 0.88,
        )
        failure = el("[data-loss]").filter(has_text="catalog.price").first
        expect(failure).to_contain_text("First of 4")
        failure.click()
        expect(el("#request-info")).to_contain_text("First of 4")
        expect(el("#hop-list")).to_contain_text("checkout.quote")
        el("#back-loss").click()
        expect(failure).to_contain_text("First of 4")
        page.keyboard.press("Escape")
        expect(el("#investigation")).to_be_hidden()
        click("Inspect state")
        click("Impact")
        expect(el(".blast")).to_contain_text("catalog.price")
        expect(el(".blast")).to_contain_text("checkout.quote")
        click("Follow on map")
        expect(el("#request-info")).to_contain_text("First of 4")
        click("Close request")
        expect(slider).to_have_value(str(index))
        click("Explore")
        page.get_by_role("dialog").get_by_role("button", name="Failures", exact=True).click()
        first = el("[data-do=event]").first
        expect(first).to_contain_text("connection_limit × 4")
        expect(first).not_to_contain_text("Request #")
        first.click()
        expect(el(".circuit")).to_contain_text("4 refused")
        click("Build")
        self.field("Starting model").select_option("broadcast")
        click("Run…")
        dialog = page.get_by_role("dialog")
        expect(dialog).to_contain_text("1,024,000,000 incoming requests")
        expect(el("#individual")).to_be_disabled()
        click("Run simulation")
        expect(dialog.get_by_role("progressbar")).to_be_visible()
        click("Cancel run")
        expect(dialog).to_contain_text("Run cancelled")
        expect(el("#individual")).to_be_disabled()
        self.assertEqual(len(self.workspace.runs), 2)
        self.assertEqual(self.errors, [])

    def test_investigation(self):
        page, click = self.page, self.click
        el = page.locator
        response = page.request.post(
            self.url + "query",
            headers={"Origin": "http://example.invalid"},
            data={"action": "library"},
        )
        self.assertEqual(response.status, 403)
        start = time.perf_counter()
        page.goto(self.url)
        click("Inspect state")
        picture = el("#picture")
        clock = self.field("Time in milliseconds")
        expect(picture).to_contain_text("4 refused")
        print(
            "Cold navigation to first evidence (ms)",
            round(1000 * (time.perf_counter() - start)),
        )
        expect(el(".circuit .refused")).to_have_count(4)
        visual = el(".circuit").bounding_box()
        self.assertLessEqual(visual["y"] + visual["height"], el("#probe").bounding_box()["y"])
        # The state inspector uses aggregate impact for grouped recordings.
        expect(page.get_by_role("button", name="Trace", exact=True)).to_have_count(0)
        expect(page.get_by_role("button", name="Impact", exact=True)).to_be_enabled()
        page.keyboard.press("ArrowLeft")
        expect(picture).to_contain_text("0 refused")
        expect(picture).to_contain_text("400 / 400")
        page.keyboard.press("ArrowRight")
        expect(picture).to_contain_text("4 refused")
        click("Play replay")
        expect(clock).not_to_have_value("1015")
        click("Pause replay")
        click("First refusal")
        click("4 refused")
        modal = page.get_by_role("dialog")
        expect(modal).to_contain_text("catalog.price")
        expect(modal).to_contain_text("1,015 ms")
        click("Close")
        expect(el("#catalog")).to_contain_text("checkout.quote")
        click("Show full run")
        expect(el("#bucket")).to_contain_text("50 ms")

        click("Explore")
        click("Scene")
        expect(el(".topology")).to_contain_text("search")
        self.field("Find service or route").press_sequentially("search")
        expect(el(".split>div .item")).to_have_count(1)
        el(".split>div .item").click()
        expect(el("article h1")).to_have_text("search")
        click("Capabilities")
        self.field("Find capability").fill("min_size")
        expect(el(".split>div")).to_contain_text("connection-pool")
        click("Telemetry")
        self.field("Metric").select_option("route.latency_ms")
        self.field("route").select_option("checkout.quote")
        el("[data-do=seek]").first.click()
        expect(el("#headline")).to_contain_text("checkout.quote")
        click("Capacity")
        expect(el(".worker:not(.heading)")).to_have_count(4)
        click("Compare")
        expect(el("h1").first).to_contain_text("0 → 3,000")
        expect(el(".comparison")).to_contain_text("Same workload inputs, seed and rules")
        page.keyboard.press("Meta+k")
        self.field("Find").press_sequentially("catalog")
        page.keyboard.press("Enter")
        expect(el("article h1")).to_have_text("catalog")

        click("Build")
        self.field("Starting model").select_option("dinner-rush")
        expect(self.field("Starting model")).to_have_value("dinner-rush")
        click("Run…")
        expect(self.field("Run scenario")).to_have_value("dinner")
        click("Run simulation")
        expect(modal).to_contain_text("virtual time")
        click("Cancel run")
        expect(modal).to_contain_text("cancelled")
        click("Back to model")
        self.assertEqual(len(self.workspace.runs), 2)
        click("Source")
        self.field("scene").fill("bad: value")
        click("Validate")
        expect(el("#feedback")).to_have_attribute("data-error", "true")
        expect(self.field("scene")).to_have_value("bad: value")
        for key in ("scene", "invariants", "scenarios"):
            click(key + ".yaml")
            source = PROJECT / f"tests/fixtures/chain/{key}.yaml"
            el("#file").set_input_files(source)
            expect(self.field(key)).to_have_value(source.read_text())
        click("Validate")
        expect(self.field("Run scenario")).to_have_value("promotion")
        # Both sequential calls have an 80 ms timeout under a 100 ms deadline.
        # The configuration warning must survive import and still allow a run.
        expect(modal).to_contain_text("160ms")
        expect(modal).to_contain_text("100ms")
        click("Run simulation")
        expect(modal).not_to_be_visible()
        recording = self.field("Recording")
        expect(recording).to_have_value("2")
        click("Inspect state")
        expect(el(".resources")).to_be_visible()
        click("Compare")
        expect(el(".comparison")).to_contain_text("Workload changed")

        recording.select_option("1")
        click("Inspect state")
        expect(picture).to_contain_text("4 refused")
        click("Build")
        # A previous import lives in this recording's tab-local draft. Restore
        # the original deployment before adjusting its replica count.
        self.field("Starting model").select_option("")
        expect(self.field("Starting model")).to_have_value("")
        click("Run…")
        replicas = self.field("search replicas")
        expect(replicas).to_have_value("15")
        # A click which commits the field edit must also start the run.
        replicas.fill("14")
        click("Run simulation")
        expect(recording).to_have_value("3", timeout=20000)
        click("Inspect state")
        expect(clock).to_have_value("1015")
        expect(el("#outcome")).to_contain_text("0 / 174,000")
        report = self.workspace.contents(3)["report"]
        self.assertEqual(report["peak_connections"]["catalog-0"], 400)
        self.assertEqual(report["routes"]["checkout.quote"]["failures"], 0)
        self.assertIn("database_pools_fit_capacity catalog", report["violations"])
        recording.select_option("1")
        click("Inspect state")
        expect(picture).to_contain_text("4 refused")
        click("Close state inspector")
        page.set_viewport_size({"width": 390, "height": 844})
        for label, content in (
            ("Inspect state", ".circuit"),
            ("Scene", ".topology"),
            ("Telemetry", "#trace .plot"),
            ("Capabilities", "article h1"),
            ("Compare", ".comparison"),
        ):
            if label == "Scene":
                click("Close state inspector")
                click("Explore")
            if label == "Telemetry":
                el(".subnav").get_by_role("button", name=label, exact=True).click()
            else:
                click(label)
            expect(el(content).first).to_be_visible()
            expect(el("#error")).not_to_be_visible()
            self.assertEqual(page.evaluate("document.body.scrollWidth"), 390, label)
            self.assertTrue(
                page.evaluate("""[...document.querySelectorAll('nav button')].every(
                b=>b.clientWidth>=b.scrollWidth)"""),
                label,
            )
        self.assertEqual(self.errors, [])


if __name__ == "__main__":
    unittest.main()
