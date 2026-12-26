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
from functools import lru_cache
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any

from backpressure import backpressure
from broadcast import broadcast
from cascade import cascade
from documents import DOCS, document, parse, write
from exchange import exchange
from grandstand import streaming, tickets
from motion import motion
from series import series
from study import Study, source

HERE = Path(__file__).resolve().parent
PROJECT = HERE.parent
Object = dict[str, Any]


def bounded(value: object, maximum: int) -> int:
    if type(value) is not int or not 0 <= value <= maximum:
        raise ValueError(f"Expected an integer between 0 and {maximum}")
    return value


def event_id(value: object) -> int:
    # DOM data attributes carry decimal strings. Don't coerce floats,
    # booleans, signs or exponent notation to a different request ID.
    if isinstance(value, str) and len(value) <= 20 and value.isascii() and value.isdecimal():
        value = int(value)
    return bounded(value, 2**64 - 1)


def forecast(graph: Object, durations: dict[str, int]) -> Object:
    """Fixed-rate carry belongs to a stream. Bound variable rates without predicting a draw."""
    totals = {name: [0, 0, 0] for name in graph["scenarios"]}
    for stream in graph["workload"]:
        row = totals[stream["scenario"]]
        span = stream["end_ms"] - stream["start_ms"]
        row[0] += span * stream["min_rps"] // 1000
        row[1] += span * stream["max_rps"] // 1000
        row[2] += 1
    return {
        name: {
            "duration_ms": durations.get(name),
            "requests": low if low == high else None,
            "streams": count,
            "large": high >= 10_000_000,
            "minimum": low,
            # Two or more individual event rows per root are impractical
            # within the engine's 4 GiB recording limit at this scale.
            "grouped": low >= 1_000_000_000,
        }
        for name, (low, high, count) in totals.items()
    }


def durations(docs: Object) -> dict[str, int]:
    # model.describe already validated durations. Its workload bounds may
    # cover only part of the scenario, so never use them as a progress target.
    try:
        cases = parse(docs)["scenarios"]["scenarios"]
    except (ValueError, TypeError):
        return {}
    result = {}
    for case in cases:
        for unit, factor in (("ms", 1), ("s", 1000), ("m", 60000)):
            text = case["duration"]
            if text.endswith(unit):
                result[case["name"]] = int(text.removesuffix(unit)) * factor
                break
    return result


def events_for_studio(page: Object, mode: str) -> Object:
    # Keep aggregate views anonymous. Only losses exposes the representative
    # for explicit, checkpoint-verified inspection of that one request.
    if mode != "detailed":
        for event in page["events"]:
            event.pop("root", None)
            event.pop("operation", None)
    return page


def overview_track(spec: Object) -> bool:
    if spec.keys() == {"metric"}:
        return spec["metric"] in ("simulation.live_operations", "simulation.failed_requests")
    return (
        spec.keys() == {"metric", "service"}
        and spec["metric"] in ("database.open_connections", "database.refused")
        and isinstance(spec["service"], str)
        and bool(spec["service"])
    )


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

    def exchange(self, *queries: tuple[str, Object]) -> list[Object]:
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
        replies = [json.loads(row) for row in output.stdout.splitlines()]
        if len(replies) != len(queries):
            raise ValueError("Incomplete RLab reply")
        for i, reply in enumerate(replies):
            if "error" in reply:
                raise ValueError(reply["error"]["message"])
            if reply["id"] != i:
                raise ValueError("Out-of-order RLab reply")
        return [r["result"] for r in replies]

    def call(self, method: str, **params):
        return self.exchange((method, params))[0]["data"]

    def follow(self, run: Object, data: Object) -> Object:
        mode = run["meta"]["mode"]
        if mode == "metrics":
            raise ValueError("Metrics recordings have no request checkpoints.")
        anchor = {
            "root": event_id(data["root"]),
            "operation": event_id(data["operation"]),
            "tick_ms": bounded(data["tick_ms"], run["meta"]["end_ms"] - 1),
            "target": data["target"],
            "kind": data["kind"],
        }
        try:
            result = self.call("request.inspect", path=run["path"], **anchor)
            return {**result, "incomplete": False}
        except ValueError as error:
            # Only a detailed archive stores the individual events. Verify
            # the entire selected row, even when the root ID is valid.
            if mode != "detailed":
                raise
            # This also runs against older engines without request.inspect.
            # Let the engine classify failures, independent of error wording.
            failures = self.call(
                "events.query",
                path=run["path"],
                root=anchor["root"],
                from_ms=anchor["tick_ms"],
                to_ms=anchor["tick_ms"] + 1,
                failures_only=True,
                limit=10000,
            )
            if not any(all(e.get(k) == v for k, v in anchor.items()) for e in failures["events"]):
                raise ValueError("Invalid failure anchor.") from error
            page = self.call("events.query", path=run["path"], root=anchor["root"], limit=10000)
            events = page["events"]
            if page["next_offset"] is not None:
                raise ValueError(
                    "This request exceeds the 10,000-event inspection limit."
                ) from error
            return {
                "events": events,
                "requests": [],
                "group_count": 1,
                "from_ms": events[0]["tick_ms"],
                "to_ms": events[-1]["tick_ms"] + 1,
                "incomplete": True,
                "warning": f"Recorded events only. Caller links unavailable. {error}",
            }

    def docs(self, name: str) -> Object:
        if name == "grandstand-tickets":
            return tickets()
        if name == "grandstand-streaming":
            return streaming()
        if name == "broadcast":
            return broadcast()
        if name == "backpressure":
            return backpressure()
        if name == "cascade":
            return cascade()
        if name == "exchange":
            return exchange()
        return {key: (self.examples[name] / f"{key}.yaml").read_text() for key in DOCS}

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
                    "workload": forecast(graph, durations(data["docs"])),
                    "axes": [
                        dict(name=n["id"], **n["replicas"])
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
            profile = forecast(graph, {})[scenario]
            if profile["minimum"] >= 2_000_000_000:
                raise ValueError(
                    "Incoming traffic alone reaches RLab’s two-billion-operation limit. Reduce rate or duration."
                )
            if profile["grouped"] and data.get("details"):
                raise ValueError("Use grouped events for a billion requests or more.")
            large = profile["large"]
            if not self.writer.acquire(blocking=False):
                raise ValueError("Another simulation is running. Your edits have been kept.")
            try:
                if len(self.runs) >= 20:
                    raise ValueError(
                        "This session has 20 recordings. Restart to open a fresh workspace."
                    )
                path = Path(temp, "result.rlab")
                result = self.record(
                    dict(
                        **params,
                        record=str(path),
                        mode="detailed" if data.get("details") else "replay",
                        bucket_ms=1000 if large else 50,
                        checkpoint_ms=200 if large else 100,
                    ),
                    data.get("ticket", ""),
                    1800 if large else 120,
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
            "resolved": json.loads(inputs["resolved"]),
            "first": events_for_studio(events, run["meta"]["mode"])["events"],
            "raw": self.editable({k: inputs[k] for k in DOCS}),
            "seed": str(run["meta"]["seed"]),
        }
        if inputs.get("timing") is not None:
            # The engine uses the original scene's minimum replica settings
            # when no separate baseline was supplied. Keep that scene fixed
            # across edits, including edits to the replica range itself.
            contents["baseline_scene"] = inputs.get("baseline_scene", inputs["scene"])
        return contents

    @staticmethod
    def editable(inputs: Object):
        try:
            return parse(inputs)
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
                "runs": [{k: v for k, v in run.items() if k != "path"} for run in self.runs],
                "system": True,
                "sample": self.study.scenario if self.study else None,
                "examples": [
                    "grandstand-tickets",
                    "grandstand-streaming",
                    "broadcast",
                    "exchange",
                    "cascade",
                    "backpressure",
                    *self.examples,
                ],
                "version": self.version,
                "metrics": self.metrics,
                "capabilities": self.capabilities,
            }
        if action == "example":
            return self.docs(data["name"])
        if action == "parse":
            return {"tree": parse(data["docs"])}
        if action == "write":
            return {"docs": write(data["tree"], compact=data.get("compact") is True)}
        if action == "model":
            return self.model(data)
        key = bounded(data["id"], len(self.runs) - 1)
        if action == "motion":
            # Share a completed projection across tabs without starting duplicate scans.
            with self.playback_lock:
                return self.playback(key)
        if action == "signals":
            return self.signals(key)
        if self.study and self.runs[key]["meta"]["scenario"] == self.study.scenario:
            if action in ("network", "link", "witnesses"):
                start = bounded(data["from"], 180000)
                end = bounded(data["to"], 180000)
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
                return self.study.entry_source(data["entry"])
            if action == "spans":
                return self.study.trace(data["trace"])
            if action == "detail":
                return self.study.detail(
                    data["actor"], bounded(data["from"], 180000), bounded(data["to"], 180000)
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
        if action == "trace":
            root = event_id(data["root"])
            offset = bounded(data.get("offset", 0), 2**64 - 1)
            return self.call("events.query", path=path, root=root, limit=10000, offset=offset)
        if action == "losses":
            start = bounded(data["from"], end - 1)
            stop = bounded(data["to"], end)
            mode = run["meta"]["mode"]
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
            # This list alone can follow the recorded representative of
            # a group. The inspector must verify it against the checkpoint.
            if mode == "metrics":
                events_for_studio(page, mode)
            return {**page, "mode": mode, "from": start, "to": stop}
        if action == "events":
            params = {k: data[k] for k in ("kind", "target", "offset") if k in data}
            page = self.call("events.query", path=path, limit=50, failures_only=True, **params)
            return events_for_studio(page, run["meta"]["mode"])
        if action == "frame":
            tick = bounded(data["tick"], end - 1)
            return self.frame(key, tick, data["service"])
        if action == "series":
            start = bounded(data["from"], end - 1)
            stop = bounded(data["to"], end)
            width = max(1, math.ceil((stop - start) / 180))
            if run["meta"]["mode"] == "metrics" or (start == 0 and stop == end and width > 1):
                bucket = run["meta"]["bucket_ms"]
                width = math.ceil(width / bucket) * bucket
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

    def _overview(self, key: int, width: int, tracks: tuple[tuple[str, str | None], ...]) -> Object:
        specs = [
            {"metric": name, "service": service} if service else {"metric": name}
            for name, service in tracks
        ]
        return self._series(key, 0, self.runs[key]["meta"]["end_ms"], width, specs)

    def _series(self, key: int, start: int, stop: int, width: int, specs: list[Object]) -> Object:
        path = self.runs[key]["path"]
        queries = []
        for spec in specs:
            allowed = {"metric", "route", "service", "replica", "destination", "status"}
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

    def _frame(self, key: int, tick: int, service: str) -> Object:
        path = self.runs[key]["path"]
        graph = self.contents(key)["graph"]
        nodes = {n["id"]: n for n in graph["nodes"]}
        node = nodes[service]
        # Decode this recording once for all reads of the same instant.
        reads = [
            ("recording.open", {"path": path}),
            ("simulation.inspect", {"at_ms": tick}),
            (
                "events.query",
                {"from_ms": tick, "to_ms": tick + 1, "failures_only": True, "limit": 10000},
            ),
        ]
        if node["kind"] == "database":
            reads.append(
                (
                    "metrics.query",
                    {
                        "service": service,
                        "metric": "database.refused",
                        "from_ms": tick,
                        "to_ms": tick + 1,
                        "bucket_ms": 1,
                    },
                )
            )
        _, inspected, events, *metrics = self.exchange(*reads)
        snap = inspected["data"][0]["snapshot"]
        actors = snap["actors"]

        def replicas(n):
            return [actors[f"{n['id']}-{i}"] for i in range(n["replicas"])]

        rows = replicas(node)
        clients = []
        for edge in graph["edges"]:
            if edge["target"] != service:
                continue
            src = nodes[edge["source"]]
            pools = [r["pools"][service] for r in replicas(src)]
            clients.append(
                {
                    "name": src["id"],
                    "replicas": len(pools),
                    "minimum": edge["pool"]["min_size"],
                    "busy": sum(p["busy"] for p in pools),
                    "idle": sum(p["idle"] for p in pools),
                }
            )
        clients.sort(key=lambda c: (-c["minimum"] * c["replicas"], c["name"]))
        requests = [r for r in snap["requests"] if r["route"] in node["routes"]]
        refused = 0
        if node["kind"] == "database":
            # The counter also includes refused warm-up opens. Grouped route
            # events alone cannot tell us this number.
            points = metrics[0]["data"]["points"]
            refused = sum(p["count"] for p in points)
        return dict(
            tick=tick,
            name=service,
            clients=clients,
            refused=refused,
            limit=(node["max_connections"] or 0) * len(rows),
            events=events_for_studio(events["data"], self.runs[key]["meta"]["mode"])["events"],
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
            "instrument.js",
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
    parser.add_argument(
        "--study", type=Path, help="Local filtered S_78126003 CSV alongside recordings"
    )
    parser.add_argument("--port", type=int, default=49175)
    parser.add_argument("recordings", type=Path, nargs="*")
    parser.add_argument(
        "--broadcast",
        action="store_true",
        help="Simulate three billion-request runs before opening Studio.",
    )
    args = parser.parse_args()
    if args.study and not args.recordings:
        parser.error("--study needs its matching RLab recordings.")
    if args.broadcast and args.recordings:
        parser.error("Choose --broadcast or existing recordings.")
    with (
        tempfile.TemporaryDirectory(prefix="rlab-ui-") as folder,
        ThreadingHTTPServer(("127.0.0.1", args.port), Handler) as server,
    ):
        ws = Workspace(args.binary.resolve(), Path(folder), args.examples)
        server.workspace = ws
        if args.broadcast:
            for cap in (80, 96, 64):
                print(f"Simulating Broadcast with {cap} database sessions…", flush=True)
                ws.model(
                    {
                        "name": f"Final · {cap} sessions",
                        "docs": broadcast(cap),
                        "scenario": "live_final",
                        "replicas": [],
                    }
                )
        elif args.recordings:
            for path in args.recordings:
                ws.add(path.resolve(), path.stem)
            if args.study:
                ws.study = Study(source(args.study))
                if not any(r["meta"]["scenario"] == ws.study.scenario for r in ws.runs):
                    parser.error("--study needs a matching S_78126003 recording.")
        else:
            for size in (12, 15):
                ws.model(
                    {
                        "name": f"Black Friday · Search × {size}",
                        "docs": ws.docs("black-friday"),
                        "scenario": "sale",
                        "replicas": [f"search={size}"],
                    }
                )
            for size in (2, 3):
                ws.model(
                    {
                        "name": f"Exchange · Lookup × {size}",
                        "docs": exchange(),
                        "scenario": "market_open",
                        "details": True,
                        "replicas": [f"nyc_lookup={size}"],
                    }
                )
        ws.contents(len(ws.runs) - 1)
        print(f"http://127.0.0.1:{server.server_port}/", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
