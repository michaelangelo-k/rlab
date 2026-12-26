"""Keep a selected route, time and failure linked across the Explore views."""

import tempfile
import threading
import unittest
from contextlib import ExitStack
from http.server import ThreadingHTTPServer
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from bridge import PROJECT, Handler, Workspace


class ExploreTest(unittest.TestCase):
    def test_from_traffic_to_failure(self):
        with (
            tempfile.TemporaryDirectory() as folder,
            ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server,
            sync_playwright() as pw,
            ExitStack() as cleanup,
        ):
            workspace = Workspace(
                PROJECT / "target/release/rlab", Path(folder), PROJECT / "examples"
            )
            workspace.model(
                {
                    "name": "Exchange",
                    "scenario": "market_open",
                    "docs": workspace.docs("exchange"),
                    "replicas": ["nyc_lookup=3"],
                    "details": True,
                }
            )
            # Join in-flight graph reads before deleting temporary recordings.
            server.daemon_threads = False
            server.workspace = workspace
            threading.Thread(target=server.serve_forever, daemon=True).start()
            cleanup.callback(server.shutdown)
            browser = pw.chromium.launch()
            page = browser.new_page(viewport={"width": 1368, "height": 820})
            page.set_default_timeout(7000)
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.goto(f"http://127.0.0.1:{server.server_port}/")

            def click(label):
                page.get_by_role("button", name=label, exact=True).click()

            def field(label):
                return page.get_by_label(label, exact=True)

            def find(route):
                page.keyboard.press("Meta+k")
                field("Find").fill(route)
                page.get_by_role("dialog").get_by_role("button", name=route, exact=True).click()

            el = page.locator
            click("Explore")
            click("Scenarios")
            streams = el(".stream")
            expect(streams).to_have_count(448)
            field("Filter traffic").fill("nyc_mobile.reserve")
            expect(streams).to_have_count(1)
            expect(streams).to_contain_text("30 req/s")
            streams.click()
            expect(el("article h2")).to_have_text("nyc_mobile.reserve")
            page.get_by_role("button", name="1. nyc_checkout.reserve").click()
            expect(el("article h2")).to_have_text("nyc_checkout.reserve")
            expect(el("article section").first).to_contain_text("nyc_basket.reserve")
            click("Back to entry")
            expect(el("article h2")).to_have_text("nyc_mobile.reserve")

            expect(field("Filter traffic")).to_have_value("nyc_mobile.reserve")
            expect(streams).to_have_count(1)

            el(".subnav").get_by_role("button", name="Failures", exact=True).click()
            field("Filter events").select_option("nyc_catalog.reserve")
            events = el(".failures section [data-do=event]")
            expect(events).to_have_count(1)
            expect(events).to_contain_text("875 ms")
            events.click()
            expect(el("#headline h1")).to_have_text("nyc_catalog.reserve")
            expect(el(".wf-summary")).to_contain_text("Request #132955")
            expect(el(".wf-fault")).to_contain_text("nyc_catalog.reserve")

            # A different market must not inherit the NYC trace or failure.
            expect(el("#probe")).to_contain_text("875 ms")
            click("Pin time")
            expect(el("#pin")).to_have_text("Unpin")
            find("sfo_mobile.track")
            expect(el("#headline h1")).to_have_text("sfo_mobile.track")
            expect(page.get_by_role("button", name="Trace", exact=True)).to_be_disabled()
            expect(el("#headline")).not_to_contain_text("refused")
            expect(el("#probe")).to_contain_text("sfo_mobile")
            expect(el("#pin")).to_have_text("Pin time")
            click("Capacity")
            expect(el(".pr-replica")).to_have_count(3)
            click("Metrics ↗")
            expect(field("service")).to_have_value("sfo_mobile")
            # A service-wide sample preserves the route. An explicit route changes it.
            el("[data-do=seek]").first.click()
            expect(el("#headline h1")).to_have_text("sfo_mobile.track")
            expect(field("Time in milliseconds")).to_have_value("0")
            click("Metrics ↗")
            field("Metric").select_option("route.latency_ms")
            expect(field("route")).to_have_value("sfo_mobile.track")
            field("route").select_option("nyc_mobile.submit")
            el("[data-do=seek]").nth(1).click()
            expect(el("#headline h1")).to_have_text("nyc_mobile.submit")
            expect(field("Time in milliseconds")).to_have_value("50")

            click("Explore")
            page.get_by_role("dialog").get_by_role("button", name="Failures", exact=True).click()
            el("summary").filter(has_text="Failed checks").click()
            el("[data-do=finding]").filter(
                has_text="database_connection_utilization nyc_catalog-0"
            ).click()
            expect(el("#detail")).to_contain_text("38 of 40 connections open")
            expect(el("#probe")).to_contain_text("nyc_catalog")
            expect(field("Time in milliseconds")).to_have_value("853")
            expect(el("#error")).not_to_be_visible()
            expect(el("#sim-time")).to_be_visible(timeout=20000)
            self.assertEqual(errors, [])
            browser.close()


if __name__ == "__main__":
    unittest.main()
