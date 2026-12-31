"""Drive the compiled Blood UI against real recordings in an isolated browser."""

import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer

from playwright.sync_api import expect, sync_playwright

from bridge import Handler
from test_bridge import workspace
from test_support import fractional_timeout, mixed, partial_model, six_hour_timeout


class BrowserTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.addCleanup(server.server_close)
        self.workspace = server.workspace = workspace(temp.name)
        server.daemon_threads = False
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

    def test_graph_and_witness_follow_identities_when_labels_swap(self):
        def docs(live, idle, work, identity="live"):
            return {
                "scene": f"""actors:
  - id: {identity}
    name: {live}
    workers: 1
    queue: {{capacity: 1}}
    routes: [{{id: get, endpoint_name: get, protocol: http1, latency_ms: {{p0: {work}, p100: {work}}}}}]
  - id: idle
    name: {idle}
    workers: 9
    routes: [{{id: other, endpoint_name: other, protocol: http1, latency_ms: {{p0: 5, p100: 5}}}}]
""",
                "scenarios": f"""scenarios:
  - name: swap
    duration: 1ms
    workload:
      - {{id: urgent, journey: {live}.get, rps: 1000, timeout_ms: 3}}
      - {{id: waiting, journey: {live}.get, rps: 1000, timeout_ms: 5}}
""",
                "invariants": f"""invariants:
  - {{name: zero, target: {live}.get, metric: success_rate, min: 100%, window: 1ms}}
""",
            }

        def record(name, inputs, **params):
            return self.workspace.model(
                dict(name=name, docs=inputs, scenario="swap", replicas=[], **params)
            )["id"]

        # Swapping names preserves both actors. A replacement with the same
        # name but a new ID must instead clear the old selection.
        original = docs("red", "green", 1)
        replacement = record("Replacement", docs("green", "red", 2, "replacement"))
        after = record("After", docs("green", "red", 2), baseline_scene=original["scene"])
        record("Before", original)
        page = self.page
        page.goto(self.url)
        panel = page.locator("#net-panel")

        def pick(name):
            search = self.field("Find a service")
            search.fill(name)
            search.press("Enter")
            expect(panel).to_have_attribute("data-actor", name)

        pick("red")
        self.click("Find path")
        expect(self.field("Destination service")).to_be_visible()
        self.field("Recording").select_option(str(after))
        expect(page.locator("#paired-summary")).to_be_visible()
        expect(panel).to_have_attribute("data-actor", "green")
        expect(self.field("Find a service")).to_be_visible()
        expect(page.locator("#snapshot")).to_be_visible()
        self.click("Inspect state")
        expect(page.locator("#headline")).to_contain_text("green.get")
        self.click("Close state inspector")

        self.click("Explore")
        self.click("Scenarios")
        streams = page.locator(".stream")
        expect(streams).to_have_count(2)
        expect(streams.filter(has_text="[urgent]")).to_contain_text("3 ms timeout")
        expect(streams.filter(has_text="[waiting]")).to_contain_text("5 ms timeout")
        self.field("Recording").select_option(str(replacement))
        expect(page.locator("#paired-summary")).to_have_count(0)
        expect(panel).to_have_attribute("data-actor", "")
        self.assertEqual(self.errors, [])

    def test_system_playback(self):
        p = self.page
        p.goto(self.url)
        self.field("Recording").select_option("0")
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
        self.field("Find a service").fill("Payments")
        self.field("Find a service").press("Enter")
        expect(p.locator("[data-row=Payments]")).to_have_attribute("aria-pressed", "true")
        expect(p.locator("#net-panel")).to_contain_text("Payments")
        self.field("Simulation time").press("ArrowRight")
        expect(p.locator("#net-panel")).to_contain_text("Payments")
        self.click("Inspect state")
        expect(p.locator("#picture")).to_be_visible()
        self.assertEqual(self.errors, [])

    def test_matched_patterns_replay_and_inspect(self):
        p = self.page
        p.goto(self.url)
        self.field("Recording").select_option("0")
        p.locator("#paired-summary").click()
        dialog = p.get_by_role("dialog")
        expect(dialog).to_contain_text("500 of 1,000 failed")
        self.click("Inspect recorded example")
        expect(p.locator("#headline")).to_contain_text("Orders.submit")
        expect(p.locator("#clock")).to_have_value("2001")
        self.click("Close state inspector")
        self.field("Simulation time").press("Home")
        self.click("Next failure")
        expect(p.locator("#now-failed")).to_have_text("25")
        self.click("Trace failures")
        self.field("Failure route").select_option("Ledger.debit")
        failure = p.locator("[data-loss]").filter(has_text="Ledger.debit").first
        expect(failure).to_contain_text("Pool full")
        failure.click()
        expect(p.locator("#request-info")).to_contain_text("Orders.submit")
        self.click("Call tree")
        expect(p.locator("#request-tree [data-hop]").first).to_be_visible()
        expect(p.locator("#request-tree")).to_contain_text("Ledger")
        self.click("Close request")
        p.locator("#traffic-patterns").click()
        expect(dialog).to_contain_text("500 failed")
        dialog.locator("summary").filter(has_text="Timing model").click()
        expect(dialog).to_contain_text("Ledger.debit · 0% at or above the 15 ms timeout")
        self.field("Traffic pattern").select_option("random")
        expect(dialog).to_contain_text("Random")
        self.click("Replay this run")
        expect(self.field("Recording")).to_have_value("2", timeout=30000)
        expect(p.locator("#traffic-patterns")).to_contain_text("random")
        self.click("Next failure")
        self.click("Trace failures")
        p.locator("[data-loss]").first.click()
        expect(p.locator("#request-info")).to_contain_text("random")
        self.click("Close request")
        self.field("Recording").select_option("1")
        expect(p.locator("#paired-summary")).not_to_contain_text("1 regression")
        self.click("Compare")
        expect(p.locator("#main")).to_contain_text("Restored pool")
        self.field("Baseline").select_option("0")
        expect(p.locator("#main")).to_contain_text("0 new failures · 500 recoveries")
        windows = p.locator("[data-list=windows]")
        expect(windows).to_contain_text("user.availability Orders.submit")
        expect(windows).to_contain_text("2–3 s")
        expect(windows).to_contain_text("Resolved")
        self.assertEqual(self.errors, [])

    def test_paired_witness_belongs_to_the_route_and_window(self):
        docs = self.workspace.docs("timeout")
        inputs = {
            **docs,
            "scene": (self.workspace.examples["timeout"] / "proposed.yaml").read_text(),
        }
        key = self.workspace.model(
            {
                "name": "Proposed",
                "docs": inputs,
                "scenario": "slowdown",
                "replicas": [],
                "baseline_scene": docs["scene"],
            }
        )["id"]
        self.assertEqual(self.workspace.contents(key)["first"][0]["target"], "orders.write")
        p = self.page
        p.goto(self.url)
        self.field("Recording").select_option(str(key))
        p.locator("#paired-summary").click()
        self.click("Inspect recorded example")
        expect(p.locator("#headline")).to_contain_text("api.submit")
        expect(p.locator("#clock")).to_have_value("405")
        self.assertEqual(self.errors, [])

    def test_paired_witness_uses_attempt_start_even_if_failure_is_late(self):
        baseline = self.workspace.docs("timeout")
        # The request at 8 ms fails in both runs. Its failure at 13 ms
        # belongs to the first window. Only the later request regresses.
        for start, root in [(11, 23), (18, 37)]:
            with self.subTest(start=start):
                docs = {
                    "scene": (self.workspace.examples["timeout"] / "proposed.yaml").read_text(),
                    "invariants": baseline["invariants"].replace("window: 1s", "window: 10ms"),
                    "scenarios": baseline["scenarios"]
                    .replace("duration: 1s", "duration: 20ms")
                    .replace(
                        "at: 400ms, duration: 200ms, extra_ms: 3}",
                        "at: 8ms, duration: 1ms, extra_ms: 8}\n"
                        f"      - {{target: orders, at: {start}ms, duration: 1ms, extra_ms: 3}}",
                    ),
                }
                key = self.workspace.model(
                    {
                        "name": f"Slow at {start} ms",
                        "docs": docs,
                        "scenario": "slowdown",
                        "replicas": [],
                        "baseline_scene": baseline["scene"],
                    }
                )["id"]
                p = self.page
                p.goto(self.url)
                self.field("Recording").select_option(str(key))
                p.locator("#paired-summary").click()
                expect(p.get_by_role("dialog")).to_contain_text("10–20 ms")
                self.click("Inspect recorded example")
                expect(p.locator("#headline")).to_contain_text("api.submit")
                expect(p.locator("#clock")).to_have_value(str(start + 5))
                trace = p.get_by_role("button", name="Trace", exact=True)
                expect(trace).to_have_text(f"Trace #{root}")
        self.assertEqual(self.errors, [])

    def test_paired_witness_at_six_hours(self):
        key = six_hour_timeout(self.workspace)
        p = self.page
        p.goto(self.url)
        self.field("Recording").select_option(str(key))
        p.locator("#paired-summary").click()
        self.click("Inspect recorded example")
        expect(p.locator("#headline")).to_contain_text("orders.write")
        expect(p.get_by_role("button", name="Trace", exact=True)).to_have_text("Trace #7")
        self.assertEqual(self.errors, [])

    def test_fractional_time_navigation(self):
        key = fractional_timeout(self.workspace)
        p = self.page
        p.goto(self.url)
        self.field("Recording").select_option(str(key))
        self.click("Next failure")
        self.click("Next interval")
        expect(p.locator("#sim-now")).to_contain_text("4.75 ms")
        self.click("Trace failures")
        rows = p.locator("[data-loss]")
        expect(rows).to_have_count(2)
        expect(rows.first).to_contain_text("#35")
        expect(rows.first).to_contain_text("4.75 ms")
        rows.first.click()
        expect(p.locator("#request-info")).to_contain_text("4.75 ms")
        p.locator("#hop-state").click()
        expect(p.locator("#clock")).to_have_value("4.75")
        expect(p.locator("#picture")).to_contain_text("4.75 ms")
        expect(p.locator("#picture")).to_contain_text("4 / 64")
        self.assertEqual(self.errors, [])

    def test_playback_keeps_mixed_pools_distinct(self):
        key = self.workspace.model(
            {"docs": mixed(), "scenario": "load", "name": "Mixed", "replicas": []}
        )["id"]
        p = self.page
        p.goto(self.url)
        self.field("Recording").select_option(str(key))
        self.click("Pools")
        rows = p.locator(".net-row")
        expect(rows.filter(has_text="postgres_simple")).to_contain_text("2 / 6")
        self.click("Play simulation")
        expect(p.locator("#sim-play")).to_have_attribute("aria-label", "Play simulation")
        expect(rows.filter(has_text="postgres_simple")).to_contain_text("2 / 6")
        expect(rows.filter(has_text="http1")).to_contain_text("2 / 5")
        self.click("Inspect state")
        self.click("Index")
        p.locator("#catalog [data-mode=Services]").click()
        for value in ["database", "services"]:
            self.field("Filter Services").select_option(value)
            expect(p.locator("#catalog .index-row").filter(has_text="mix")).to_have_count(1)
        self.assertEqual(self.errors, [])

    def test_omitted_traffic_remains_visible_next_to_outcomes(self):
        # The second stream has 1,000 requests. Its p99.9995 needs at least
        # 200,000 observations. Only the independent 20 requests can be run.
        key = self.workspace.model(partial_model())["id"]
        p = self.page
        p.goto(self.url)
        self.field("Recording").select_option(str(key))
        expect(p.locator(".rollup")).to_contain_text("20 included requests")
        expect(p.locator(".rollup")).to_contain_text("1 excluded route")
        p.locator("#traffic-patterns").click()
        expect(p.locator(".pattern-detail")).to_contain_text("20 included requests")
        expect(p.locator(".pattern-detail")).to_contain_text("excluded routes: other.get")
        self.assertEqual(self.errors, [])

    def test_model_summary_identifies_the_proposed_curve(self):
        # The baseline has fixed 1 ms replies. Under the proposal, changing
        # only the interpolation curve moves p99 across the 3 ms objective.
        model = partial_model()
        docs = model["docs"]
        docs["scene"] = docs["scene"].replace("p0: 1, p100: 1", "p0: 0, p100: 10")
        docs["scenarios"] = docs["scenarios"].replace("rps: 20", "rps: 100")
        docs["invariants"] = docs["invariants"].replace("percentile: 50", "percentile: 99")
        key = self.workspace.model(model)["id"]
        p = self.page
        p.goto(self.url)
        self.field("Recording").select_option(str(key))
        p.locator("#traffic-patterns").click()
        rows = p.locator(".pattern-list button")
        info = p.locator(".pattern-detail")
        for number, curve in [(1, "Exponential"), (2, "Linear")]:
            rows.filter(has_text=f"Steady · Run 1 · Model {number}").click()
            info.locator("summary").filter(has_text="Timing model").click()
            expect(info).to_contain_text(f"Proposed · {curve} · independent")
            expect(info).to_contain_text("Baseline measurements")
            expect(info).to_contain_text("p100 1 ms")
            expect(info).to_contain_text("Proposed measurements")
            expect(info).to_contain_text("p100 10 ms")
            result = "passed" if number == 1 else "failed"
            expect(info).to_contain_text("user.fast api.submit · passed → " + result)
        self.assertEqual(self.errors, [])

    def test_graph(self):
        from adapters.study import Call, Study

        p = self.page
        self.workspace.study = Study(
            [
                Call("T_1", "0", "Orders", "Payments", "rpc", "price", 0, 237),
                Call("T_1", "0.1", "Payments", "Ledger", "db", "read", 1, 4),
                Call("T_2", "0", "Ledger", "Orders", "rpc", "slow", 1100, 110),
            ]
        )
        self.workspace.study.scenario = self.workspace.runs[-1]["meta"]["scenario"]
        self.workspace.study.info = {
            **self.workspace.study.info,
            "scenario": self.workspace.study.scenario,
        }
        p.goto(self.url)
        self.field("Recording").select_option("0")
        self.click("Investigate")
        self.click("Observed")
        expect(p.locator("#net-count")).to_contain_text("3 links")
        self.click("Expand graph")
        expect(p.locator(".net-side")).to_be_hidden()
        self.click("Show inspector")
        self.click("Any slow calls")
        expect(p.locator("#net-count")).to_contain_text("2 / 3 links")
        self.click("Clear filters ×")
        p.locator("#net-brush").press("Home")
        expect(p.locator("#net-window")).to_contain_text("0:01")
        p.locator("#net-window").click()
        self.field("Find a service").fill("Orders")
        self.field("Find a service").press("Enter")
        expect(p.locator("#net-panel")).to_contain_text("Payments")
        self.field("Neighborhood depth").select_option("1")
        self.field("Neighborhood direction").select_option("in")
        expect(p.locator("#net-count")).to_contain_text("1 / 3 links")
        expect(p.locator(".net-row")).to_have_count(1)
        expect(p.locator(".net-fan")).to_contain_text("Ledger")
        self.field("Neighborhood depth").select_option("0")
        self.click("Find path")
        self.field("Destination service").fill("Ledger")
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
        expect(p.locator(".sp-picked.sp-match")).to_contain_text("Orders")
        self.click("← Investigate")
        expect(p.locator("#net-panel")).to_contain_text("237 ms")
        self.click("Simulation")
        expect(p.locator("#net-panel")).to_contain_text("Orders")
        self.assertEqual(self.errors, [])

    def test_system_and_observed_trace(self):
        from adapters.study import Call, Study

        p = self.page
        self.workspace.study = Study(
            [
                Call("T_1", "0", "Orders", "Payments", "rpc", "price", 0, 7),
                Call("T_1", "0.1", "Payments", "Ledger", "db", "read", 1, 4),
                Call("T_2", "0", "Ledger", "Orders", "rpc", "slow", 1100, 110),
            ]
        )
        self.workspace.study.scenario = self.workspace.runs[-1]["meta"]["scenario"]
        self.workspace.study.info = {
            **self.workspace.study.info,
            "scenario": self.workspace.study.scenario,
        }
        p.goto(self.url)
        self.field("Recording").select_option("0")
        self.click("Investigate")
        self.click("Observed")
        expect(p.locator("#tracks")).to_contain_text("Orders")
        wave = p.locator(".main-wave .pulse")
        wave.click(position={"x": wave.bounding_box()["width"] / 120, "y": 8})
        expect(p.locator("#net-window")).to_contain_text("0:01 – 0:02")
        # The selected service stays pinned even during a quiet interval.
        expect(p.locator("[data-row=Payments] span").last).to_have_text("0")
        expect(p.locator("[data-row=Ledger] span").last).to_have_text("1")
        expect(p.locator("[data-row=Orders] span").last).to_have_text("1")
        p.locator("#net-window").click()
        expect(p.locator("[data-row=Payments] span").last).to_have_text("7 ms")
        self.field("Find a service").fill("unknown-name")
        expect(p.locator("#lanes")).to_have_text("No matching services")
        self.field("Find a service").fill("Payments")
        expect(p.locator(".signal")).to_have_count(1)
        p.locator(".signal").click(position={"x": 40, "y": 15})
        p.locator(".service-traces").click()
        p.locator("dialog > div button").first.click()
        expect(p.locator("#page")).to_contain_text("T_1")
        p.locator("[data-do=system]").first.click()
        expect(p.locator("#net-panel")).to_contain_text("Payments")
        self.click("Simulation")
        expect(p.locator("#tracks")).to_contain_text("Payments")
        self.assertEqual(self.errors, [])
