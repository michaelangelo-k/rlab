"""Local Alibaba 2022 shard 0 study. Observations and synthetic stress stay separate."""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
import re
from collections import Counter, defaultdict, deque
from dataclasses import dataclass
from pathlib import Path
from typing import TypedDict

SECONDS = 180
SCALE = 1
SLOW_MS = 100


@dataclass(frozen=True)
class Call:
    tid: str
    idx: str
    u: str
    d: str
    mode: str
    iface: str
    t: int
    ms: int

    @property
    def path(self) -> tuple[str, str, str, str]:
        return self.u, self.d, self.mode, self.iface


def read_calls(path: Path) -> list[Call]:
    if path.stat().st_size > 32 * 1024**2:
        raise ValueError("Expected the filtered CSV for a single online service.")
    with path.open(newline="") as file:
        rows = []
        for r in csv.DictReader(file):
            call = Call(
                *(r[k] for k in ("tid", "idx", "u", "d", "mode", "iface")),
                int(r["t"]),
                int(r["ms"]),
            )
            if not (
                0 <= call.t < SECONDS * 1000
                and call.ms >= 0
                and all(re.fullmatch(r"MS_[0-9]+", name) for name in (call.u, call.d))
                and call.u != call.d
                and call.mode in {"mc", "db", "mq", "http", "rpc"}
            ):
                raise ValueError("Expected cleaned Alibaba shard 0 calls.")
            rows.append(call)
    if not rows or len({(r.tid, r.idx) for r in rows}) != len(rows):
        raise ValueError("Expected unique trace and call identifiers.")
    return sorted(rows, key=lambda r: (r.t, r.tid, r.idx))


def quantile(values: list[int], pct: int) -> int:
    return sorted(values)[math.ceil(len(values) * pct / 100) - 1]


class Edge(TypedDict):
    source: str
    target: str
    calls: int
    slow: int
    p99: int
    modes: dict[str, int]


class Network(TypedDict):
    edges: list[Edge]


class LinkTrace(TypedDict):
    id: str
    count: int
    slow: int
    max: int


class LinkInterface(TypedDict):
    name: str
    mode: str
    count: int
    p99: int


class Link(Edge):
    traces: list[LinkTrace]
    interfaces: list[LinkInterface]


class WitnessTrace(TypedDict):
    id: str
    spans: list[str]


class WitnessPath(TypedDict):
    nodes: list[str]
    traces: list[WitnessTrace]


class Witnesses(TypedDict):
    hops: int | None
    paths: list[WitnessPath]


def _check_interval(start: int, end: int) -> None:
    if type(start) is not int or type(end) is not int or not 0 <= start < end <= SECONDS * 1000:
        raise ValueError("Invalid observation interval.")


def _edge(calls: list[Call]) -> Edge:
    return {
        "source": calls[0].u,
        "target": calls[0].d,
        "calls": len(calls),
        "slow": sum(r.ms >= SLOW_MS for r in calls),
        "p99": quantile([r.ms for r in calls], 99),
        "modes": dict(sorted(Counter(r.mode for r in calls).items())),
    }


def entry_name(path: tuple[str, str, str, str], number: int, via: bool) -> str:
    caller, target, mode, _ = path
    owner = caller if via else target
    return f"{owner}.{mode}_{'to' if via else 'from'}_{target if via else caller}_{number}"


def path_id(path: tuple[str, str, str, str]) -> str:
    # A display number can change when an unrelated path is added. Use
    # the source tuple, including the unabridged interface, for identity.
    return hashlib.sha256(json.dumps(path, separators=(",", ":")).encode()).hexdigest()


def project(rows: list[Call], scale: int = SCALE, percentile: int = 95) -> dict:
    """One journey per observed path. Model single-hop contention without inferring fanout."""
    paths = defaultdict(list)
    latencies = defaultdict(list)
    for r in rows:
        paths[r.path].append(r)
        latencies[r.d].append(r.ms)

    # Cache lookups at a relay are direct demand on the cache. External callers
    # retain dispatch and a pool even when their only outbound calls are cache.
    def hop(p):
        return p[2] != "mc" or p[0] not in latencies

    arrivals = {p[1] for p in paths if hop(p)}
    links = {(p[0], p[1]) for p in paths if hop(p)}
    actors = sorted(set(latencies) | {r.u for r in rows})
    latency = {d: max(1, min(20, quantile(v, 50))) for d, v in latencies.items()}

    def windows(calls, split):
        groups = defaultdict(list)
        for c in calls:
            sec = c.t // 1000
            groups[sec // split].append(sec)
        for group in groups.values():
            start = min(group)
            duration = max(group) + 1 - start
            rate = max(1, round(len(group) * scale / duration))
            while rate > 0:
                yield start, duration, min(rate, 1000000)
                rate -= 1000000

    # Spend the remaining streams on the busiest paths first.
    schedule = {p: list(windows(v, SECONDS)) for p, v in paths.items()}
    left = 4096 - sum(map(len, schedule.values()))
    if left < 0 or len(paths) + len(arrivals) > 4096:
        raise ValueError("This service exceeds the engine's study budget.")
    for p in sorted(paths, key=lambda p: (-len(paths[p]), p)):
        if not left:
            break
        for period in (5, 10, 30, 60):
            finer = list(windows(paths[p], period))
            cost = len(finer) - len(schedule[p])
            if cost <= left:
                schedule[p] = finer
                left -= cost
                break

    demand = defaultdict(lambda: [0] * SECONDS)

    def capacity(key):
        active = [v for v in demand[key] if v]
        return max(1, math.ceil(quantile(active, percentile) / 1000) + 1)

    def route(identity, name, latency_ms):
        # The projection assumes a constant full response latency per receiver.
        # A dispatching route includes the call it makes.
        return {
            "id": identity,
            "endpoint_name": name,
            "protocol": "http1",
            "latency_ms": {"p0": latency_ms, "p100": latency_ms},
        }

    routes = defaultdict(list)
    for d in sorted(arrivals):
        routes[d].append(route("receive", "receive", latency[d]))
    workload, journeys, rules = [], [], []
    for number, p in enumerate(sorted(paths), 1):
        u, d, _, _ = p
        via = hop(p)
        origin = u if via else d
        entry = entry_name(p, number, via)
        operation = entry.split(".", 1)[1]
        identifier = path_id(p)
        routes[origin].append(route("route_" + identifier, operation, latency[d]))
        calls = [{"id": "invoke", "target": d + ".receive"}] if via else []
        journeys.append({"entry": entry, "calls": calls})
        rules.append(
            {
                "name": entry + ".availability",
                "target": entry,
                "metric": "success_rate",
                "min": "99.9%",
                "window": "10s",
            }
        )
        segments = Counter()
        for start, length, rate in sorted(schedule[p]):
            segments[start] += 1
            workload.append(
                {
                    "id": f"offer_{identifier}_{start}_{segments[start]}",
                    "journey": entry,
                    "start": f"{start}s",
                    "duration": f"{length}s",
                    "rps": rate,
                }
            )
            for second in range(start, start + length):
                demand[d][second] += rate * latency[d]
                if via:
                    demand[u][second] += rate * max(1, latency[d])
                    demand[u, d][second] += rate * latency[d]
    connections = defaultdict(list)
    for u, d in sorted(links):
        connections[u].append(
            {"target": d, "protocol": "http1", "pool": {"size": capacity((u, d))}, "timeout_ms": 50}
        )
    scene = [
        {
            "id": a,
            "name": a,
            "workers": capacity(a),
            "replicas": 1,
            "routes": routes[a],
            "connections": connections[a],
        }
        for a in actors
    ]
    case = {
        "name": "S_78126003",
        "duration": f"{SECONDS}s",
        "workload": workload,
        "journeys": journeys,
        "events": [],
    }
    return {
        "scene": {"actors": scene},
        "scenarios": {"scenarios": [case]},
        "invariants": {"invariants": rules},
    }


class Study:
    """An observation index independent of the simulator's recording."""

    scenario = "S_78126003"

    def __init__(self, rows: list[Call]):
        self.info = {
            "scenario": self.scenario,
            "source": "Alibaba 2022",
            "duration": SECONDS * 1000,
            "slow_ms": SLOW_MS,
        }
        self.by_actor = defaultdict(list)
        self.by_trace = defaultdict(list)
        self.by_pair: dict[tuple[str, str], list[Call]] = defaultdict(list)
        self.linked = Counter()
        self.parents: dict[tuple[str, str], Call] = {}
        self.paths = defaultdict(Counter)
        self.peers = defaultdict(set)
        samples = defaultdict(list)
        receiving = {call.d for call in rows}
        bins = [0] * SECONDS
        for r in rows:
            self.by_actor[r.d].append(r)
            self.by_actor[r.u].append(r)
            self.by_trace[r.tid].append(r)
            self.by_pair[r.u, r.d].append(r)
            samples[r.path].append(r)
            self.paths[r.u][r.path] += 1
            self.peers[r.u].add(r.d)
            self.peers[r.d].add(r.u)
            bins[r.t // 1000] += 1
        self.by_target = receiving
        self.origins = {}
        for path, observations in samples.items():
            u, d, mode, _ = path
            owner = d if mode == "mc" and u in receiving else u
            self.origins[f"{owner}.route_{path_id(path)}"] = observations
        self.info["mapped_routes"] = sorted(self.origins)
        for tid, trace in self.by_trace.items():
            spans = {r.idx: r for r in trace}
            for r in trace:
                parent = spans.get(r.idx.rpartition(".")[0])
                if parent and parent.d == r.u:
                    self.parents[tid, r.idx] = parent
                    self.linked[tid] += 1
        services = []
        for name, calls in sorted(self.by_actor.items()):
            counts = [0] * SECONDS
            slow = [0] * SECONDS
            for r in calls:
                counts[r.t // 1000] += 1
                slow[r.t // 1000] += int(r.ms >= SLOW_MS)
            services.append(
                {
                    "name": name,
                    "calls": counts,
                    "slow": slow,
                    "p99": quantile([r.ms for r in calls], 99),
                    "peers": len(self.peers[name]),
                }
            )
        self.overview = {
            "rows": services,
            "width": 1000,
            **self.info,
            "bins": bins,
            "traces": len(self.by_trace),
            "paths": sum(map(len, self.paths.values())),
        }

    def entry_source(self, route_id: str) -> dict | None:
        calls = self.origins.get(route_id)
        if not calls:
            return None
        first = calls[0]
        return {
            "explanation": (
                "Direct cache demand · no caller pool"
                if first.mode == "mc" and first.u in self.by_target
                else None
            ),
            "caller": first.u,
            "target": first.d,
            "interface": first.iface,
            "mode": first.mode,
            "count": len(calls),
            "calls": [
                {"id": tid, "count": n} for tid, n in Counter(r.tid for r in calls).most_common()
            ],
        }

    def network(self, start: int, end: int) -> Network:
        """One directed edge per observed caller and target, including direct cache calls."""
        _check_interval(start, end)
        edges = []
        for pair in sorted(self.by_pair):
            calls = [r for r in self.by_pair[pair] if start <= r.t < end]
            if calls:
                edges.append(_edge(calls))
        return {"edges": edges}

    def witnesses(
        self, source: str, target: str, start: int, end: int, minimum: int, slow: bool
    ) -> Witnesses:
        """Find recorded parent chains at the shortest distance in the filtered graph."""
        if source not in self.by_actor or target not in self.by_actor:
            raise ValueError("Invalid service.")
        if type(minimum) is not int or minimum < 1 or type(slow) is not bool:
            raise ValueError("Invalid link filters.")
        outgoing: dict[str, set[str]] = defaultdict(set)
        for edge in self.network(start, end)["edges"]:
            if edge["calls"] >= minimum and (not slow or edge["slow"]):
                outgoing[edge["source"]].add(edge["target"])

        # Breadth-first distance is enough. Never enumerate combinations of graph edges.
        distance = {source: 0}
        queue = deque([source])
        while queue and target not in distance:
            actor = queue.popleft()
            for peer in outgoing[actor]:
                if peer not in distance:
                    distance[peer] = distance[actor] + 1
                    queue.append(peer)
        hops = distance.get(target)
        if not hops:
            return {"hops": hops, "paths": []}

        # Each observed last call has at most one ancestor chain. All starts must be in
        # the window, even if another call on the same pair passed the link filters.
        best: dict[tuple[str, ...], dict[str, tuple[int, tuple[str, ...]]]] = defaultdict(dict)
        for last in self.by_actor[target]:
            if last.d != target:
                continue
            chain: list[Call] = []
            call: Call | None = last
            for level in reversed(range(hops)):
                if call is None or not start <= call.t < end:
                    break
                if distance.get(call.u) != level or call.d not in outgoing[call.u]:
                    break
                chain.append(call)
                call = self.parents.get((call.tid, call.idx))
            if len(chain) != hops:
                continue
            chain.reverse()
            nodes = (source, *(r.d for r in chain))
            rank = (-chain[0].ms, tuple(r.idx for r in chain))
            winners = best[nodes]
            if last.tid not in winners or rank < winners[last.tid]:
                winners[last.tid] = rank

        paths: list[WitnessPath] = []
        for nodes, winners in sorted(best.items(), key=lambda p: (-len(p[1]), p[0])):
            traces: list[WitnessTrace] = [
                {"id": tid, "spans": list(winners[tid][1])}
                for tid in sorted(winners, key=lambda tid: (winners[tid][0], tid))
            ]
            paths.append({"nodes": list(nodes), "traces": traces})
        return {"hops": hops, "paths": paths}

    def link(self, source: str, target: str, start: int, end: int) -> Link:
        """Rank traces using only calls on this link that started in the selected window."""
        _check_interval(start, end)
        calls = [r for r in self.by_pair.get((source, target), []) if start <= r.t < end]
        if not calls:
            raise ValueError("No calls observed on this link in the selected interval.")

        by_trace: dict[str, list[int]] = defaultdict(list)
        by_interface: dict[tuple[str, str], list[int]] = defaultdict(list)
        for r in calls:
            by_trace[r.tid].append(r.ms)
            by_interface[r.iface, r.mode].append(r.ms)
        traces: list[LinkTrace] = [
            {
                "id": tid,
                "count": len(times),
                "slow": sum(t >= SLOW_MS for t in times),
                "max": max(times),
            }
            for tid, times in by_trace.items()
        ]
        traces.sort(key=lambda t: (-t["max"], -t["count"], t["id"]))
        interfaces: list[LinkInterface] = [
            {"name": name, "mode": mode, "count": len(times), "p99": quantile(times, 99)}
            for (name, mode), times in by_interface.items()
        ]
        interfaces.sort(key=lambda i: (-i["count"], i["name"], i["mode"]))
        return {**_edge(calls), "traces": traces, "interfaces": interfaces}

    def detail(self, actor: str, start: int, end: int) -> dict:
        _check_interval(start, end)
        if actor not in self.by_actor:
            raise ValueError("Invalid service.")
        calls = [r for r in self.by_actor[actor] if start <= r.t < end]
        traces = Counter(r.tid for r in calls)
        incoming = Counter(r.u for r in calls if r.d == actor)
        outgoing = Counter(r.d for r in calls if r.u == actor)
        latencies = [r.ms for r in calls]

        def summary(tid):
            trace = self.by_trace[tid]
            start = min(r.t for r in trace)
            return {
                "id": tid,
                "t": start,
                "calls": len(trace),
                "linked": self.linked[tid],
                "duration": max(r.t + r.ms for r in trace) - start,
            }

        return {
            "incoming": incoming.most_common(),
            "outgoing": outgoing.most_common(),
            "modes": Counter(r.mode for r in calls).most_common(),
            "counts": len(calls),
            "times": [quantile(latencies, p) for p in (50, 95, 99, 100)] if calls else [],
            "traces": [
                summary(tid)
                for tid in sorted(traces, key=lambda tid: (-self.linked[tid], -traces[tid], tid))
            ],
        }

    def trace(self, tid: str) -> dict:
        if tid not in self.by_trace:
            raise ValueError("Unknown observation trace.")
        trace = self.by_trace[tid]
        return {
            "id": tid,
            "start": min(r.t for r in trace),
            "end": max(r.t + r.ms for r in trace),
            "rows": [
                {
                    "id": r.idx,
                    "u": r.u,
                    "d": r.d,
                    "mode": r.mode,
                    "iface": r.iface,
                    "t": r.t,
                    "ms": r.ms,
                    "parent": parent.idx if (parent := self.parents.get((tid, r.idx))) else "",
                }
                for r in trace
            ],
        }


def source(path: Path) -> list[Call]:
    # The label and assumptions of this case study belong only to this exact selection.
    if (
        path.stat().st_size > 32 * 1024**2
        or hashlib.sha256(path.read_bytes()).hexdigest()
        != "71c9e9e47a5ee1bd6f4580fc5152f05470ab679731595f7877dbed20af8ecdf1"
    ):
        raise ValueError("Use trace_import.py with v2022 CallGraph_0 and S_78126003.")
    return read_calls(path)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("csv", type=Path)
    cli.add_argument("folder", type=Path)
    cli.add_argument("--percentile", type=int, choices=(95, 100), default=95)
    args = cli.parse_args()
    docs = project(source(args.csv), percentile=args.percentile)
    args.folder.mkdir(parents=True, exist_ok=True)
    for name, obj in docs.items():
        (args.folder / (name + ".json")).write_text(json.dumps(obj, separators=(",", ":")))
