"""Loopback transport for a single local RLab workspace. No arbitrary RPC proxy."""

from __future__ import annotations

import argparse
import json
import math
import mimetypes
import subprocess
import tempfile
import threading
import time
from collections.abc import Callable
from decimal import Decimal
from functools import lru_cache
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

from adapters.study import Study, source
from documents import DOCS, compact_text, document, load, parse, write
from motion import motion
from series import bucket_count, series

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parent
Object = dict[str, Any]


def bounded(value: object, maximum: int) -> int:
    if type(value) is not int or not 0 <= value <= maximum:
        raise ValueError(f"Expected an integer between 0 and {maximum}")
    return value


def instant(value: object, end: float, *, inclusive=False) -> float:
    if type(value) not in (int, float) or not 0 <= value <= end or (value == end and not inclusive):
        raise ValueError(f"Expected a time within the recording ending at {end} ms")
    if round(value, 9) != value:
        raise ValueError("Time must be a whole number of picoseconds")
    return value


def event_id(value: object) -> int:
    # DOM data attributes carry decimal strings. Don't coerce floats,
    # booleans, signs or exponent notation to a different request ID.
    if isinstance(value, str) and len(value) <= 20 and value.isascii() and value.isdecimal():
        value = int(value)
    return bounded(value, 2**64 - 1)


def overview_track(spec: Object) -> bool:
    if spec.keys() == {"metric"}:
        return spec["metric"] in ("simulation.live_operations", "simulation.failed_requests")
    return (
        spec.keys() == {"metric", "service"}
        and spec["metric"] in ("database.open_connections", "database.refused")
        and isinstance(spec["service"], str)
        and bool(spec["service"])
    )


def witness_failure(
    events: list[Object], check: Object, new_root: str | None, follow: Callable[[Object], Object]
) -> Object | None:
    """Match the exact start of this attempt, including retries in the same trace."""
    window = check["after"]

    def newly_failed(event):
        return (
            new_root is not None
            and event["logical_root"] == new_root
            and event["root"] == event["operation"]
        )

    for event in sorted(events, key=newly_failed, reverse=True):
        # If both runs had failures, only identify a root known to have
        # switched from success to failure. A failed child alone cannot tell us.
        if check["before"]["failures"] and not newly_failed(event):
            continue
        for start in follow(event)["events"]:
            if (
                start["kind"] in ("start", "retry")
                and start["target"] == event["target"]
                and start["logical_operation"] == event["logical_operation"]
                and window["start_ms"] <= start["tick_ms"] < window["end_ms"]
            ):
                return event
    return None


class Workspace:
    def __init__(self, binary: Path, folder: Path, examples: Path):
        self.binary = binary
        self.study: Study | None = None
        self.playback = lru_cache(maxsize=6)(lambda key: motion(self, key))
        self.playback_lock = threading.Lock()
        self.signals = lru_cache(maxsize=4)(lambda key: series(self, key))
        self.folder = folder
        self.examples = {p.name: p for p in sorted(examples.iterdir()) if p.is_dir()}
        self.runs: list[Object] = []
        self.writer = threading.Lock()
        self.active: Object | None = None
        self.overview = lru_cache(maxsize=24)(self._overview)
        self.frame = lru_cache(maxsize=128)(self._frame)
        self.contents = lru_cache(maxsize=8)(self._contents)
        self.readers = threading.BoundedSemaphore(2)
        self.version = self.call("system.version")
        self.metrics = self.call("metrics.list")
        self.capabilities = self.call("system.capabilities")
        self.schema = self.call("system.schema")

    def exchange(self, *queries: tuple[str, Object], exact=False) -> list[Object]:
        # A fresh child bounds the lifetime of a job and isolates file selection.
        data = "".join(
            json.dumps({"jsonrpc": "2.0", "id": i, "method": method, "params": params}) + "\n"
            for i, (method, params) in enumerate(queries)
        )
        with self.readers:
            output = subprocess.run(
                [self.binary, "api", "--stdio"],
                input=data,
                capture_output=True,
                text=True,
                timeout=120,
                check=True,
            )
        number = Decimal if exact else float
        replies = [json.loads(row, parse_float=number) for row in output.stdout.splitlines()]
        if len(replies) != len(queries):
            raise ValueError("Incomplete RLab reply")
        for i, reply in enumerate(replies):
            if "error" in reply:
                raise ValueError(reply["error"]["message"])
            if reply["id"] != i:
                raise ValueError("Out-of-order RLab reply")
        return [r["result"] for r in replies]

    def call(self, method: str, *, exact=False, **params):
        return self.exchange((method, params), exact=exact)[0]["data"]

    def follow(self, run: Object, data: Object, *, exact=False) -> Object:
        return self.call(
            "request.inspect",
            exact=exact,
            path=run["path"],
            logical_operation=data["logical_operation"],
            kind=data["kind"],
        )

    def paired_failure(self, run: Object, name: str) -> Object | None:
        # Neither the displayed window nor the browser's clock can retain
        # single-picosecond differences after hours. Read both sides of the
        # membership test directly from the recording as decimal milliseconds.
        report = self.call("recording.report", path=run["path"], exact=True)[0]
        pair = report["paired"]
        check = next((c for c in pair["checks"] if c["name"] == name), None)
        if not check or not check["witness"] or check["witness"] != pair["selected"]:
            return None
        route = report["objectives"][name]["route_id"]
        graph = self.contents(run["id"])["graph"]
        node = next(n for n in graph["nodes"] if route in n["route_ids"])
        target = node["routes"][node["route_ids"].index(route)]
        # Failures are indexed by completion. Let Rust use the recording's
        # exact end so attempts that finish after the window remain eligible.
        page = self.call(
            "events.query",
            path=run["path"],
            from_ms=f"{Decimal(check['after']['start_ms']):f}ms",
            target=target,
            failures_only=True,
            limit=50,
        )
        calibration = report["calibration"]
        selected = calibration["runs"][calibration["selected_run"]]
        return witness_failure(
            page["events"],
            check,
            selected["first_new_failure"],
            lambda event: self.follow(run, event, exact=True),
        )

    def docs(self, name: str) -> Object:
        directory = self.examples[name]
        extension = "yaml" if (directory / "scene.yaml").exists() else "json"
        return {key: (directory / f"{key}.{extension}").read_text() for key in DOCS}

    def record(self, params: Object, ticket: str, limit: int) -> Object:
        """Only this request owns the child. Other requests can read status or signal it."""
        with subprocess.Popen(
            [self.binary, "api", "--stdio"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        ) as proc:
            sequence = 0

            def rpc(method: str, values: Object) -> Object:
                nonlocal sequence
                sequence += 1
                request = {"jsonrpc": "2.0", "id": sequence, "method": method, "params": values}
                proc.stdin.write(json.dumps(request) + "\n")
                proc.stdin.flush()
                line = proc.stdout.readline()
                if not line:
                    raise ValueError("The simulation stopped before a report was available.")
                reply = json.loads(line)
                if "error" in reply:
                    if reply["error"]["code"] == -32004:
                        raise ValueError("Run cancelled. Your inputs are still here.")
                    raise ValueError(reply["error"]["message"])
                if reply["id"] != sequence:
                    raise ValueError("Unexpected job reply")
                return reply["result"]

            timeout = threading.Timer(limit, proc.kill)
            timeout.start()
            try:
                job = rpc("experiment.run", {**params, "async": True})["data"]["job"]
                ref = {"job": job}
                progress = {"ticket": ticket, "tick": 0, "cancel": False}
                self.active = progress
                while True:
                    if progress["cancel"]:
                        rpc("job.cancel", ref)
                        break
                    status = rpc("job.status", ref)["data"]
                    progress["tick"] = status["tick_ms"]
                    if status["state"] == "finished":
                        break
                    time.sleep(0.08)
                return rpc("job.result", {**ref, "wait": True})
            finally:
                self.active = None
                timeout.cancel()
                proc.stdin.close()

    def model(self, data: Object) -> Object:
        # The RPC treats string parameters as filesystem paths. Never forward a
        # browser-supplied filename. Preserve YAML and duplicate-key validation.
        with tempfile.TemporaryDirectory(dir=self.folder) as temp:
            paths = {}
            for key in DOCS:
                value = document(data["docs"][key], key)
                filename = Path(temp, key + ".yaml")
                filename.write_text(value)
                paths[key] = str(filename)
            graph = self.call("model.describe", scene=paths["scene"], scenarios=paths["scenarios"])
            if data.get("describe"):
                return {
                    "scenarios": graph["scenarios"],
                    "workload": graph["scenario_info"],
                    "axes": [
                        dict(name=n["id"], actor_id=n["actor_id"], **n["replicas"])
                        for n in graph["nodes"]
                        if isinstance(n["replicas"], dict)
                    ],
                }
            scenario = data["scenario"]
            if scenario not in graph["scenarios"]:
                raise ValueError("Select a scenario from this model.")
            params = dict(**paths, scenario=scenario, replicas=data["replicas"])
            if "baseline_scene" in data:
                baseline = Path(temp, "baseline_scene.yaml")
                baseline.write_text(document(data["baseline_scene"], "baseline_scene"))
                params["baseline_scene"] = str(baseline)
            checks = self.call("model.validate", **params)
            if data.get("validate"):
                return checks[0]["configuration"]
            if data.get("run_id") is not None:
                params["run_id"] = data["run_id"]
            if not self.writer.acquire(blocking=False):
                raise ValueError("Another simulation is running. Your edits have been kept.")
            try:
                path = Path(temp, "result.rlab")
                result = self.record(
                    dict(
                        **params,
                        record=str(path),
                        bucket_ms=50,
                        checkpoint_ms=100,
                    ),
                    data.get("ticket", ""),
                    1800,
                )
                # Calibration can finish with findings but no compatible run.
                if not path.is_file():
                    evidence = result["data"][0].get("calibration") or {}
                    rejected = evidence.get("rejected")
                    if rejected:
                        reason = rejected[0]["reason"]
                        raise ValueError(f"No recording. Calibration failed. {reason}")
                    raise ValueError("RLab finished without creating a recording.")
                dest = self.folder / f"{len(self.runs)}.rlab"
                path.rename(dest)
                return self.add(dest, str(data["name"])[:80], result["code"])
            finally:
                self.writer.release()

    def add(self, path: Path, name: str, code: int | None = None) -> Object:
        metadata = self.call("recording.metadata", path=str(path))
        key = len(self.runs)
        self.runs.append(
            {"path": str(path), "name": name, "meta": metadata, "code": code, "id": key}
        )
        return {"id": key}

    def _contents(self, key: int) -> Object:
        run = self.runs[key]
        payload = {"path": run["path"]}
        _, graph, report, inputs, events = [
            r["data"]
            for r in self.exchange(
                ("recording.open", payload),
                ("recording.describe", {"include_pools": True}),
                ("recording.report", {}),
                ("recording.inputs", {}),
                ("events.query", {"failures_only": True, "limit": 1}),
            )
        ]
        contents = {
            "graph": graph,
            "report": report[0],
            "docs": {k: inputs[k] for k in DOCS},
            "resolved": json.loads(compact_text(load(inputs["resolved"]))),
            "first": events["events"],
            "raw": self.editable({k: inputs[k] for k in DOCS}),
        }
        evidence = report[0]["calibration"]
        self.runs[key]["run_id"] = evidence["runs"][evidence["selected_run"]]["id"]
        if inputs.get("baseline_scene") is not None:
            contents["baseline_scene"] = inputs["baseline_scene"]
        return contents

    def editable(self, inputs: Object):
        try:
            return parse(inputs, self.schema)
        except (ValueError, TypeError):
            return None

    def request(self, data: Object) -> Object:
        action = data["action"]
        if not isinstance(action, str):
            raise TypeError("Invalid action")
        if action in ("progress", "cancel"):
            active = self.active
            if not active or not active["ticket"] or data.get("ticket") != active["ticket"]:
                return {"running": False}
            if action == "cancel":
                active["cancel"] = True
            return {"running": True, "tick": active["tick"], "cancelling": active["cancel"]}
        if action == "library":
            return {
                "runs": [
                    {
                        "id": run["id"],
                        "name": run["name"],
                        "code": run["code"],
                        "meta": {
                            k: run["meta"][k]
                            for k in ("duration_ms", "end_ms", "bucket_ms", "scenario", "pattern")
                        },
                    }
                    for run in self.runs
                ],
                "system": True,
                "sample": self.study.info if self.study else None,
                "examples": list(self.examples),
                "schema": self.schema,
                "version": self.version,
                "metrics": self.metrics,
                "capabilities": self.capabilities,
            }
        if action == "example":
            return self.docs(data["name"])
        if action == "parse":
            return {"tree": parse(data["docs"], self.schema)}
        if action == "write":
            return {"docs": write(data["tree"], self.schema, compact=data.get("compact") is True)}
        if action == "pin":
            docs = data["docs"]
            tree = parse(docs, self.schema)
            changed = False
            for actor in tree["scene"]["actors"]:
                bounds = actor.get("replicas")
                if isinstance(bounds, dict):
                    value = data["axes"].get(actor["id"], bounds["min"])
                    if not int(bounds["min"]) <= int(value) <= int(bounds["max"]):
                        raise ValueError(f"Check the replica count for {actor['name']}.")
                    actor["replicas"] = value
                    changed = True
            return {
                "scene": write(tree, self.schema, compact=True)["scene"]
                if changed
                else docs["scene"]
            }
        if action == "model":
            return self.model(data)
        key = bounded(data["id"], len(self.runs) - 1)
        if action == "replay":
            # Use only the original recording's inputs. Replay IDs do not
            # select paths and cannot replace a scene or change a predicate.
            origin = self.runs[key].get("origin", key)
            previous = self.contents(origin)
            report = previous["report"]
            selected = next(
                (r for r in report["calibration"]["runs"] if r["id"] == data["run_id"]), None
            )
            if selected is None:
                raise ValueError("Select an executed run.")
            existing = next(
                (
                    r
                    for r in self.runs
                    if r.get("origin", r["id"]) == origin and r.get("run_id") == selected["id"]
                ),
                None,
            )
            if existing:
                return {"id": existing["id"]}
            scene = previous["resolved"]
            model = {
                "name": self.runs[origin]["name"]
                + " · "
                + selected["pattern"]
                + " "
                + str(selected["repetition"] + 1),
                "docs": previous["docs"],
                "scenario": report["scenario"],
                "run_id": selected["id"],
                "ticket": data["ticket"],
            }
            if "baseline_scene" in previous:
                model["baseline_scene"] = previous["baseline_scene"]
            axes = self.model({**model, "describe": True})["axes"]
            sizes = {a["id"]: a.get("replicas", 1) for a in scene["actors"]}
            model["replicas"] = [a["name"] + "=" + str(sizes[a["actor_id"]]) for a in axes]
            replay = self.model(model)
            self.runs[replay["id"]].update(origin=origin, run_id=selected["id"])
            return replay
        if action == "motion":
            # Share a completed projection across tabs without starting duplicate scans.
            with self.playback_lock:
                return self.playback(key)
        if action == "signals":
            return self.signals(key)
        if self.study and self.runs[key]["meta"]["scenario"] == self.study.scenario:
            if action in ("network", "link", "witnesses"):
                start = bounded(data["from"], self.study.info["duration"])
                end = bounded(data["to"], self.study.info["duration"])
                if action == "network":
                    return self.study.network(start, end)
                if action == "witnesses":
                    if not isinstance(data["slow"], bool):
                        raise TypeError("Expected a slow-link filter.")
                    return self.study.witnesses(
                        data["source"],
                        data["target"],
                        start,
                        end,
                        bounded(data["minimum"], 1_000_000_000),
                        data["slow"],
                    )
                return self.study.link(data["source"], data["target"], start, end)
            if action == "sample":
                return self.study.overview
            if action == "origin":
                return self.study.entry_source(data["route_id"])
            if action == "spans":
                return self.study.trace(data["trace"])
            if action == "detail":
                return self.study.detail(
                    data["actor"],
                    bounded(data["from"], self.study.info["duration"]),
                    bounded(data["to"], self.study.info["duration"]),
                )
        if action == "open":
            return self.contents(key)
        run = self.runs[key]
        path = run["path"]
        end = run["meta"]["end_ms"]
        if action == "compare":
            other = self.runs[bounded(data["before"], len(self.runs) - 1)]
            return self.call("experiments.compare", path=other["path"], other=path)
        if action == "follow":
            return self.follow(run, data)
        if action == "paired_failure":
            return {"event": self.paired_failure(run, data["name"])}
        if action == "trace":
            root = event_id(data["root"])
            offset = bounded(data.get("offset", 0), 2**64 - 1)
            return self.call("events.query", path=path, root=root, limit=10000, offset=offset)
        if action == "losses":
            start = instant(data["from"], end)
            stop = instant(data["to"], end, inclusive=True)
            page = self.call(
                "events.query",
                path=path,
                from_ms=start,
                to_ms=stop,
                failures_only=True,
                target=data.get("target"),
                kind=data.get("kind"),
                root=event_id(data["root"]) if data.get("root") is not None else None,
                offset=bounded(data.get("offset", 0), 2**64 - 1),
                limit=50,
            )
            return {**page, "from": start, "to": stop}
        if action == "events":
            params = {k: data[k] for k in ("kind", "target", "offset") if k in data}
            page = self.call("events.query", path=path, limit=50, failures_only=True, **params)
            return page
        if action == "frame":
            tick = instant(data["tick"], end)
            return self.frame(key, tick, data["service"])
        if action == "series":
            start = instant(data["from"], end)
            stop = instant(data["to"], end, inclusive=True)
            bucket = run["meta"]["bucket_ms"]
            unit = bucket if start == 0 and stop == end and end > 180 else min(1, bucket)
            width = round(
                unit * max(1, math.ceil(bucket_count(round(stop - start, 9), unit) / 180)), 9
            )
            specs = data["tracks"]
            if (
                not isinstance(specs, list)
                or not 1 <= len(specs) <= 3
                or not all(isinstance(s, dict) for s in specs)
            ):
                raise ValueError("Select one to three tracks.")
            # Only cache plots that can't expand to a separate series per
            # route or replica. The run ID separates same-scenario controls.
            if start == 0 and stop == end and all(overview_track(t) for t in specs):
                return self.overview(
                    key, width, tuple((t["metric"], t.get("service")) for t in specs)
                )
            return self._series(key, start, stop, width, specs)
        raise ValueError("Unknown workspace action")

    def _overview(
        self, key: int, width: float, tracks: tuple[tuple[str, str | None], ...]
    ) -> Object:
        specs = [
            {"metric": name, "service": service} if service else {"metric": name}
            for name, service in tracks
        ]
        return self._series(key, 0, self.runs[key]["meta"]["end_ms"], width, specs)

    def _series(
        self, key: int, start: float, stop: float, width: float, specs: list[Object]
    ) -> Object:
        path = self.runs[key]["path"]
        stop = min(stop, self.runs[key]["meta"]["end_ms"])
        queries = []
        for spec in specs:
            allowed = {"metric", "route", "service", "replica", "destination", "protocol", "status"}
            params = {k: spec[k] for k in allowed if k in spec}
            queries.append(
                (
                    "metrics.query",
                    dict(**params, from_ms=start, to_ms=stop, bucket_ms=width),
                )
            )
        return {
            "tracks": [
                r["data"] for r in self.exchange(("recording.open", {"path": path}), *queries)[1:]
            ]
        }

    def _frame(self, key: int, tick: float, service: str) -> Object:
        path = self.runs[key]["path"]
        graph = self.contents(key)["graph"]
        nodes = {n["id"]: n for n in graph["nodes"]}
        node = nodes[service]
        # Only report failures at this instant. Including later events makes
        # the inspector attribute them to the wrong worker state.
        stop = f"{Decimal(str(tick)) + Decimal('0.000000001'):f}ms"
        # Decode this recording once for all reads of the same instant.
        reads = [
            ("recording.open", {"path": path}),
            ("simulation.inspect", {"at_ms": tick}),
            (
                "events.query",
                {"from_ms": tick, "to_ms": stop, "failures_only": True, "limit": 10000},
            ),
        ]
        if node.get("max_connections") is not None:
            reads.append(
                (
                    "metrics.query",
                    {
                        "service": service,
                        "metric": "database.refused",
                        "from_ms": tick,
                        "to_ms": stop,
                        "bucket_ms": 1,
                    },
                )
            )
        _, inspected, events, *metrics = self.exchange(*reads)
        snap = inspected["data"][0]["snapshot"]
        actors = snap["actors"]

        def replicas(n):
            return [actors[f"{n['id']}-{i}"] for i in range(n["replicas"])]

        rows = [{**r, "open": r["postgres_sessions"]} for r in replicas(node)]
        clients = []
        for edge in graph["edges"]:
            if edge["target"] != service:
                continue
            src = nodes[edge["source"]]
            pools = []
            for replica in replicas(src):
                by_peer = replica["pools"]
                key_name = service if service in by_peer else service + "#" + edge["protocol"]
                pools.append(by_peer[key_name])
            clients.append(
                {
                    "name": src["id"],
                    "protocol": edge["protocol"],
                    "outstanding": [p["outstanding_by_replica"] for p in pools],
                    "active": sum(sum(p["outstanding_by_replica"].values()) for p in pools),
                    "replicas": len(pools),
                    "minimum": edge["pool"]["min_size"],
                    "busy": sum(p["busy"] for p in pools),
                    "idle": sum(p["idle"] for p in pools),
                }
            )
        clients.sort(key=lambda c: (-c["minimum"] * c["replicas"], c["name"]))
        requests = [r for r in snap["requests"] if r["route"] in node["routes"]]
        refused = 0
        if node.get("max_connections") is not None:
            # Include refused warm-up opens that have no request events.
            points = metrics[0]["data"]["points"]
            refused = sum(p["count"] for p in points)
        return dict(
            tick=tick,
            name=service,
            clients=clients,
            refused=refused,
            limit=(node["max_connections"] or 0) * len(rows),
            events=events["data"]["events"],
            more=events["data"]["next_offset"] is not None,
            replicas=[{k: r[k] for k in ("busy", "workers", "queued", "open")} for r in rows],
            requests=[
                f"#{r['id']}  {r['route']} · {r['state']} · {r['elapsed_ms']} ms"
                for r in requests[:30]
            ],
            live=len(requests),
            **{k: sum(row[k] for row in rows) for k in ("busy", "workers", "queued", "open")},
        )


class Handler(BaseHTTPRequestHandler):
    def send(self, code, body, mime="application/json"):
        self.send_response(code)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header(
            "Content-Security-Policy",
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; "
            "frame-ancestors 'none'; base-uri 'none'; form-action 'none'; object-src 'none'",
        )
        self.end_headers()
        self.wfile.write(body)

    def valid_host(self):
        return self.headers.get("Host") == f"127.0.0.1:{self.server.server_port}"

    def do_GET(self):
        if not self.valid_host():
            return self.send(403, b"{}")
        name = "index.html" if self.path == "/" else self.path[1:]
        if name == "favicon.ico":
            return self.send(204, b"")
        if name not in (
            "index.html",
            "studio.css",
            "host.js",
            "display.js",
            "ui.wasm",
            "fields.js",
            "build.js",
            "build.css",
            "layout.js",
            "timing.js",
            "instrument.js",
            "evidence.js",
            "patterns.js",
            "catalog.js",
            "impact.js",
            "system.js",
            "network.js",
            "investigate.js",
            "investigate.css",
            "request.js",
            "request-map.js",
            "playhead.js",
            "flow.js",
            "service-evidence.js",
            "service-evidence.css",
            "playback.css",
            "network.css",
            "paths.js",
            "territory.js",
            "canvas.js",
            "connections.js",
            "system.css",
            "pressure.css",
            "spans.js",
            "spans.css",
            "replay.css",
        ):
            return self.send(404, b"{}")
        self.send(200, (HERE / name).read_bytes(), mimetypes.guess_type(name)[0])

    def do_POST(self):
        if (
            not self.valid_host()
            or self.path != "/query"
            or self.headers.get("Origin") != "http://" + self.headers["Host"]
            or self.headers.get("Content-Type") != "application/json"
        ):
            return self.send(403, b"{}")
        try:
            length = bounded(int(self.headers["Content-Length"]), 16 * 1024**2)
            result = self.server.workspace.request(json.loads(self.rfile.read(length)))
            self.send(200, json.dumps(result, separators=(",", ":")).encode())
        except (BrokenPipeError, ConnectionResetError):
            return
        except subprocess.TimeoutExpired:
            self.send(408, b'{"error":"RLab exceeded the two-minute local query limit."}')
        except (KeyError, ValueError, TypeError, OSError, subprocess.SubprocessError) as error:
            self.send(400, json.dumps({"error": str(error)}).encode())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, default=PROJECT / "target/release/rlab")
    parser.add_argument("--examples", type=Path, default=PROJECT / "examples")
    parser.add_argument("--study", type=Path, help="Local filtered trace CSV alongside recordings")
    parser.add_argument("--port", type=int, default=49175)
    parser.add_argument("recordings", type=Path, nargs="*")
    args = parser.parse_args()
    if args.study and not args.recordings:
        parser.error("--study needs its matching RLab recordings.")
    with (
        tempfile.TemporaryDirectory(prefix="rlab-ui-") as folder,
        ThreadingHTTPServer(("127.0.0.1", args.port), Handler) as server,
    ):
        ws = Workspace(args.binary.resolve(), Path(folder), args.examples)
        server.workspace = ws
        if args.recordings:
            for path in args.recordings:
                ws.add(path.resolve(), path.stem)
            if args.study:
                ws.study = Study(source(args.study))
                if not any(r["meta"]["scenario"] == ws.study.scenario for r in ws.runs):
                    parser.error("--study needs a matching recording.")
            ws.contents(len(ws.runs) - 1)
        print(f"http://127.0.0.1:{server.server_port}/", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
