"""Follow a rare refusal through the model editor and a controlled rerun."""

import tempfile
import threading
import time
import unittest
from http.server import ThreadingHTTPServer
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from bridge import PROJECT, Handler, Workspace


class ExchangeTest(unittest.TestCase):
    def test_investigate(self):
        with (
            tempfile.TemporaryDirectory() as folder,
            ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server,
            sync_playwright() as pw,
        ):
            ws = server.workspace = Workspace(
                PROJECT / "target/release/rlab", Path(folder), PROJECT / "examples"
            )
            ws.model(
                {
                    "name": "Exchange",
                    "docs": ws.docs("exchange"),
                    "scenario": "market_open",
                    "replicas": ["nyc_lookup=3"],
                    "details": True,
                }
            )
            threading.Thread(target=server.serve_forever, daemon=True).start()
            browser = pw.chromium.launch()
            p = browser.new_page(viewport={"width": 1280, "height": 720})
            p.set_default_timeout(10000)
            errors = []
            p.on("pageerror", lambda e: errors.append(str(e)))
            loc = p.locator

            def click(name):
                p.get_by_role("button", name=name, exact=True).click()

            def field(name):
                return p.get_by_label(name, exact=True)

            start = time.perf_counter()
            p.goto(f"http://127.0.0.1:{server.server_port}/")
            expect(loc("#tracks")).to_be_visible(timeout=20000)
            click("Next failure")
            expect(loc("#tracks")).to_contain_text("nyc_catalog")
            click("Inspect state")
            expect(loc(".pressure")).to_contain_text("40 / 40")
            print(
                "Exchange navigation to measured capacity (ms)",
                round(1000 * (time.perf_counter() - start)),
            )
            expect(loc("#outcome")).to_contain_text("4 / 33,156")
            expect(loc("#outcome")).to_contain_text("2,688 journeys")
            expect(loc("#headline h1")).to_have_text("nyc_catalog.reserve")
            expect(loc("#probe")).to_contain_text("875 ms")
            # 3 x 8 lookup holds a minimum of 24. Quotes owns the remaining 16.
            # At the refusal, 11 + 2 idle sessions consume slots, leaving 27 leased.
            idle = loc(".pressure button.pr-line span:last-child").all_text_contents()
            self.assertEqual(sorted(map(int, idle)), [2, 11])
            expect(loc(".pressure")).to_contain_text("27 / 80")
            click("Trace")
            expect(loc(".waterfall")).to_contain_text("Request #132955")
            expect(loc(".waterfall")).to_contain_text("13 operations")
            fault = loc(".wf-fault").first
            expect(fault).to_be_in_viewport(ratio=0.95)
            expect(fault).to_contain_text("nyc_catalog.reserve")
            expect(fault).to_contain_text("0 ms")
            fault.focus()
            p.keyboard.press("ArrowLeft")
            expect(loc("#probe")).to_contain_text("874 ms")
            expect(fault).to_be_focused()
            fault.click()
            expect(loc("#probe")).to_contain_text("875 ms")
            click("Pin time")
            p.keyboard.press("Shift+ArrowLeft")
            expect(loc("#probe")).to_contain_text("Δ -10 ms")
            click("First refusal")
            expect(loc("#probe")).to_contain_text("875 ms")
            click("Dependencies")
            expect(loc(".ip-walk")).to_contain_text("nyc_mobile.reserve")
            expect(loc(".ip-walk")).to_contain_text("nyc_quotes.reserve")
            expect(loc(".ip-walk")).to_contain_text("nyc_catalog.reserve")
            click("Index")
            click("Routes")
            field("Search Routes").fill("nyc_catalog.submit")
            loc(".index-row").first.click()
            expect(loc("#headline h1")).to_have_text("nyc_catalog.submit")
            expect(loc("#headline")).not_to_contain_text("First connection")
            expect(p.get_by_role("button", name="Trace", exact=True)).to_be_disabled()
            expect(loc(".ip-path")).to_contain_text("Possible path")
            click("Index")
            click("Checks")
            field("Search Checks").fill("nyc_mobile.reserve")
            loc(".index-row").first.click()
            expect(loc("#detail")).to_contain_text("99.9%")
            click("Edit rule")
            expect(field("Name")).to_have_value("nyc_mobile.reserve.availability")
            click("Back")
            click("First refusal")
            click("Inspect nyc_lookup")
            expect(loc("dialog")).to_contain_text("11")
            click("Edit nyc_lookup")
            expect(field("Replicas this run")).to_have_value("3")
            click("Fit all")
            expect(loc("[data-node]")).to_have_count(364)
            expect(loc(".wire.active")).to_have_count(3)
            click("Focus selection")
            expect(loc("[data-node]")).to_have_count(4)
            field("Replicas this run").fill("2")
            click("Run…")
            expect(field("nyc_lookup replicas")).to_have_value("2")
            click("Run simulation")
            expect(field("Recording")).to_have_value("1", timeout=30000)
            click("Inspect state")
            expect(loc("#headline h1")).to_have_text("nyc_catalog.reserve")
            expect(loc("#probe")).to_contain_text("875 ms")
            expect(loc("#outcome")).to_contain_text("0 / 33,156")
            click("Compare")
            expect(loc(".comparison h1")).to_contain_text("4 → 0")
            expect(loc(".comparison")).to_contain_text("Failed checks · 31 → 0")
            expect(loc(".compared")).to_contain_text("nyc_catalog.reserve")
            expect(loc(".compared")).to_contain_text("nyc_lookup")
            expect(loc(".comparison")).to_contain_text("Same workload")
            before, after = (ws.contents(i)["report"] for i in [0, 1])
            self.assertEqual(len(before["violations"]), 31)
            self.assertEqual(len(after["violations"]), 0)
            self.assertEqual(before["peak_connections"]["nyc_catalog-0"], 40)
            self.assertEqual(after["peak_connections"]["nyc_catalog-0"], 34)
            self.assertEqual(errors, [])
            expect(loc("#error")).to_be_hidden()
            browser.close()
            server.shutdown()
