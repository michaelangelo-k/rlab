"""Grandstand uses readable identities all the way from inputs to recorded failures."""

import json
import tempfile
import unittest
from pathlib import Path

from backpressure import backpressure
from bridge import PROJECT, Workspace
from cascade import cascade
from grandstand import streaming, tickets


def numbered_inputs(docs):
    """Compare every setting and edge using declaration positions as identities."""
    data = {k: json.loads(v) for k, v in docs.items()}
    ids = {}
    for i, actor in enumerate(data["scene"]["actors"]):
        name = actor.pop("name")
        ids[name] = i
        for j, route in enumerate(actor.get("routes", actor.get("operations"))):
            field = "endpoint_name" if "endpoint_name" in route else "operation_name"
            ids[f"{name}.{route.pop(field)}"] = (i, j)
    for actor in data["scene"]["actors"]:
        for link in actor.get("connections", []):
            link["target"] = ids[link["target"]]
    for rule in data["invariants"]["invariants"]:
        del rule["name"]
        rule["target"] = ids[rule["target"]]
    for case in data["scenarios"]["scenarios"]:
        del case["name"]
        for event in case["events"]:
            event["target"] = ids[event["target"]]
        for source in case["workload"]:
            source["journey"] = ids[source["journey"]]
        for journey in case["journeys"]:
            journey["entry"] = ids[journey["entry"]]
            steps = {}
            for index, call in enumerate(journey["calls"]):
                call["target"] = ids[call["target"]]
                if "id" in call:
                    steps[call.pop("id")] = index
                if "after" in call:
                    call["after"] = [steps[step] for step in call["after"]]
    return data


class GrandstandTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.ws = Workspace(
            PROJECT / "target/release/rlab", Path(folder.name), PROJECT / "examples"
        )

    def test_existing_workloads_keep_every_setting_and_edge(self):
        for original, model in ((cascade, tickets), (backpressure, streaming)):
            with self.subTest(model=model.__name__):
                self.assertEqual(numbered_inputs(original()), numbered_inputs(model()))

    def test_matched_inputs(self):
        for model, scenario, actors, routes in (
            (tickets, "Grandstand-Tickets", 364, 2688),
            (streaming, "Grandstand-Streaming", 304, 2080),
        ):
            with self.subTest(scenario=scenario):
                incident, control = model(), model(healthy=True)
                self.assertEqual(incident["scene"], control["scene"])
                self.assertEqual(incident["invariants"], control["invariants"])
                case = json.loads(incident["scenarios"])["scenarios"][0]
                self.assertTrue(case["events"])
                self.assertEqual(case["name"], scenario)
                self.assertEqual(len(case["journeys"]), routes)
                self.assertEqual(
                    dict(case, events=[]), json.loads(control["scenarios"])["scenarios"][0]
                )
                nodes = json.loads(incident["scene"])["actors"]
                self.assertEqual(len(nodes), actors)
                for node in nodes:
                    self.assertRegex(node["name"], r"^[A-Z][a-z]+(-[A-Z][a-z]+)+(-[0-9]+)?$")
                    for op in node.get("routes", node.get("operations")):
                        action = op.get("endpoint_name", op.get("operation_name"))
                        self.assertRegex(action, r"^[A-Z][a-z]+(-[A-Z][a-z]+)+$")
                rules = json.loads(incident["invariants"])["invariants"]
                self.assertEqual(
                    {r["name"] for r in rules},
                    {j["entry"] + ".Success-Rate" for j in case["journeys"]},
                )
                for docs in (incident, control):
                    self.ws.model(
                        {"docs": docs, "scenario": scenario, "replicas": [], "validate": True}
                    )

    def record(self, docs, scenario, detailed=False):
        result = self.ws.model(
            {
                "name": scenario,
                "docs": docs,
                "scenario": scenario,
                "replicas": [],
                "details": detailed,
            }
        )
        return result["id"]

    def test_toronto_hold(self):
        incident = self.record(tickets(), "Grandstand-Tickets", detailed=True)
        result = self.ws.contents(incident)
        first = result["first"][0]
        trace = self.ws.request({"action": "trace", "id": incident, "root": first["root"]})
        self.assertEqual(
            [e["target"] for e in trace["events"] if e["kind"] == "start"],
            [
                "Toronto-Ticket-Site.Hold-Seats",
                "Toronto-Box-Office.Reserve-Seats",
                "Toronto-Ticket-Offers.Check-Offer",
                "Toronto-Seat-Inventory.Check-Seats",
                "Toronto-Hold-Manager.Create-Hold",
                "Toronto-Seat-Writer.Save-Hold",
                "Toronto-Seat-Database.Insert-Hold",
            ],
        )
        self.assertEqual(first["kind"], "acquire_timeout")
        control = self.record(tickets(healthy=True), "Grandstand-Tickets")
        healthy = self.ws.contents(control)["report"]
        self.assertEqual(result["report"]["requests"], healthy["requests"])
        self.assertEqual(healthy["failed_requests"], 0)

    def test_streaming_rights(self):
        scenario = "Grandstand-Streaming"
        forecast = self.ws.model({"docs": streaming(), "describe": True})["workload"][scenario]
        self.assertEqual(forecast["requests"], 1_024_000_000)

        def sample(docs):
            # Keep every stream at full rate for a short peak and matched control.
            traffic = json.loads(docs["scenarios"])
            case = traffic["scenarios"][0]
            case["duration"] = "80ms"
            case["events"] = [
                dict(e, at="10ms", duration="60ms")
                for e in case["events"]
                if e["target"] == "New-York-Rights-Database" and e["extra_ms"] == 5
            ]
            docs["scenarios"] = json.dumps(traffic)
            return self.ws.contents(self.record(docs, scenario))["report"]

        incident, control = sample(streaming()), sample(streaming(healthy=True))
        self.assertEqual(incident["requests"], control["requests"])
        self.assertEqual(control["failed_requests"], 0)
        routes = incident["routes"]
        self.assertGreater(routes["New-York-Rights-Database.Check-Rights"]["failures"], 0)
        self.assertGreater(routes["New-York-Web-Licensing.Issue-License"]["failures"], 0)
        self.assertGreater(routes["New-York-Video-Server-01.Request-License"]["failures"], 0)
        self.assertEqual(routes["New-York-Video-Server-01.Stream-Video"]["failures"], 0)
