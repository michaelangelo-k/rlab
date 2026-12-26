"""Follow a failed seat hold through Studio's compiled UI and back to the same window."""

import tempfile
import threading
import unittest
from contextlib import ExitStack
from http.server import ThreadingHTTPServer
from pathlib import Path

from playwright.sync_api import expect, sync_playwright

from bridge import PROJECT, Handler, Workspace


class GrandstandBrowserTest(unittest.TestCase):
    def test_follow_toronto_hold(self):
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
                    "name": "Grandstand · Tickets",
                    "scenario": "Grandstand-Tickets",
                    "docs": workspace.docs("grandstand-tickets"),
                    "replicas": [],
                    "details": True,
                }
            )
            server.daemon_threads = False
            server.workspace = workspace
            threading.Thread(target=server.serve_forever, daemon=True).start()
            cleanup.callback(server.shutdown)
            browser = pw.chromium.launch()
            cleanup.callback(browser.close)
            page = browser.new_page(viewport={"width": 1440, "height": 900})
            page.set_default_timeout(10000)
            errors = []
            page.on("pageerror", lambda error: errors.append(str(error)))
            page.goto(f"http://127.0.0.1:{server.server_port}/")

            def click(label):
                page.get_by_role("button", name=label, exact=True).click()

            def check_names():
                self.assertNotIn("yyz", page.locator("body").inner_text().lower())

            expect(page.get_by_label("Simulation time")).to_be_visible(timeout=20000)
            click("Next failure")
            window = page.locator("#sim-now")
            expect(window).to_have_text("650 ms – 700 ms")
            expect(page.locator("#now-failed")).to_have_text("1")
            click("Trace failures")
            failure = page.locator("[data-loss]").filter(has_text="Toronto · Seat Database")
            expect(failure).to_contain_text("Insert hold")
            expect(failure).to_contain_text("699 ms")
            check_names()
            failure.click()

            tree = page.locator("#request-tree")
            expect(tree.get_by_text("Toronto", exact=True)).to_be_visible(timeout=12000)
            hops = tree.get_by_role("option")
            expect(hops).to_have_count(7)
            expect(tree.locator("[data-parent-link]")).to_have_count(6)
            # Verify rendered SVG labels. Tooltips could still contain the full
            # name even when the visible text was shortened or clipped.
            for index, pair in enumerate(
                (
                    ("Ticket Site", "Hold seats"),
                    ("Box Office", "Reserve seats"),
                    ("Ticket Offers", "Check offer"),
                    ("Seat Inventory", "Check seats"),
                    ("Hold Manager", "Create hold"),
                    ("Seat Writer", "Save hold"),
                    ("Seat Database", "Insert hold"),
                )
            ):
                for text in pair:
                    label = hops.nth(index).locator("text").filter(has_text=text)
                    expect(label).to_be_in_viewport(ratio=0.95)
            expect(page.locator("#request-info h2")).to_have_text("Toronto · Hold seats")
            expect(page.locator("#request-info [aria-current=true]")).to_contain_text("Insert hold")
            check_names()
            click("Inspect state at this operation →")
            expect(page.locator("#probe")).to_contain_text("699 ms")
            expect(page.locator("#headline h1")).to_contain_text("Toronto · Seat Database")
            check_names()
            click("Close state inspector")
            expect(tree).to_be_visible()
            click("Close request")
            expect(window).to_have_text("650 ms – 700 ms")
            expect(page.locator("#now-failed")).to_have_text("1")

            # Load the other saved model. Editable identifiers retain their exact keys.
            click("Build")
            page.get_by_label("Starting model").select_option(label="Grandstand · Streaming")
            expect(page.get_by_label("Name", exact=True)).to_have_value("Atlanta-Video-Server-01")
            expect(page.locator("#error")).to_be_hidden()
            self.assertEqual(errors, [])
