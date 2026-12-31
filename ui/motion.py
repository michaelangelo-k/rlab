"""Aligned playback tracks from existing RLab recording buckets.

Count events across replicas. For a gauge, show the busiest replica's peak
in each interval. Adding replica peaks would fabricate simultaneous load.
"""

from __future__ import annotations

from collections.abc import Iterator
from typing import TYPE_CHECKING, TypedDict

from series import bucket_count

if TYPE_CHECKING:
    from bridge import Object, Workspace


class Actor(TypedDict):
    name: str
    calls: list[int]
    failed: list[int]
    queue: list[int]
    inflight: list[int]
    workers: list[int | None]
    workerFull: list[int]
    refused: list[int]


class Connection(TypedDict):
    source: str
    target: str
    protocol: str
    grants: list[int]
    busy: list[int]
    waiting: list[int]
    limit: int
    full: list[int]
    touch: list[int]


class Motion(TypedDict):
    width: float
    duration: float
    rows: list[Actor]
    edges: list[Connection]
    requests: list[int]
    failedRequests: list[int]


def _points(
    workspace: Workspace, path: str, duration: float, width: float, metric: str, columns: int
) -> Iterator[Object]:
    # The model limits replicas and pools to 100,000 apiece, also the point
    # limit of metrics.query. Keep only a smaller page in memory if possible.
    if not columns:
        return
    page = max(1, 48_000 // columns)
    bins = bucket_count(duration, width)
    for start in range(0, bins, page):
        end = min(start + page, bins)
        data = workspace.call(
            "metrics.query",
            path=path,
            metric=metric,
            from_ms=round(start * width, 9),
            bucket_ms=width,
            **({"to_ms": round(end * width, 9)} if end < bins else {}),
        )
        expected = columns * (end - start)
        if data["source"] != "recording" or len(data["points"]) != expected:
            raise ValueError(f"Incomplete recording for {metric}.")
        yield from data["points"]
        del data  # Release the decoded page before fetching its successor.


def motion(workspace: Workspace, key: int) -> Motion:
    path = workspace.runs[key]["path"]
    contents = workspace.contents(key)
    graph = contents["graph"]
    report = contents["report"]
    signals = workspace.signals(key)
    width, duration = signals["width"], signals["duration"]
    bins = bucket_count(duration, width)

    rows = {
        row["name"]: Actor(
            name=row["name"],
            calls=row["calls"],
            failed=row["failed"],
            queue=[0] * bins,
            inflight=[0] * bins,
            workers=[None] * bins,
            workerFull=[0] * bins,
            refused=[0] * bins,
        )
        for row in signals["rows"]
    }
    edges = {
        (edge["source"], edge["target"], edge["protocol"]): Connection(
            source=edge["source"],
            target=edge["target"],
            protocol=edge["protocol"],
            grants=[0] * bins,
            busy=[0] * bins,
            waiting=[0] * bins,
            limit=edge["pool"]["size"],
            full=[0] * bins,
            touch=[0] * bins,
        )
        for edge in graph["edges"]
    }

    def points(metric: str, columns: int = 1) -> Iterator[Object]:
        return _points(workspace, path, duration, width, metric, columns)

    requests = [p["count"] for p in points("simulation.requests")]
    failed = [p["count"] for p in points("simulation.failed_requests")]
    if sum(requests) != report["requests"] or sum(failed) != report["failed_requests"]:
        raise ValueError("Recorded request counts disagree with the run report.")

    replicas = {n["id"]: n["replicas"] for n in graph["nodes"]}
    databases = sum(n["replicas"] for n in graph["nodes"] if n.get("max_connections") is not None)
    pools = sum(replicas[source] for source, _, _ in edges)
    for p in points("replica.inflight", sum(replicas.values())):
        actor = rows[p["service"]]
        i = round(p["start_ms"] / width)
        actor["inflight"][i] = max(actor["inflight"][i], p["max"])
        actor["workerFull"][i] = max(actor["workerFull"][i], p["at_capacity_ms"])
        # Worker changes apply to the entire service. A bucket spanning a
        # change has no single capacity and must retain the recorded null.
        actor["workers"][i] = p["capacity"]

    # A queue of capacity zero always rejects immediately.
    actors = contents["resolved"]["actors"]
    if any(a.get("queue", {}).get("capacity", 0) for a in actors):
        for p in points("replica.queued", sum(replicas.values())):
            actor = rows[p["service"]]
            i = round(p["start_ms"] / width)
            actor["queue"][i] = max(actor["queue"][i], p["max"])
    for p in points("database.refused", databases):
        rows[p["service"]]["refused"][round(p["start_ms"] / width)] += p["count"]

    # A grant precedes any connection refusal. Same-tick returns are visible
    # in the transition peak but do not imply a full ms of pool occupancy.
    for p in points("pool.acquire_ms", pools):
        edge = edges[p["service"], p["destination"], p["protocol"]]
        edge["grants"][round(p["start_ms"] / width)] += p["count"]
    for p in points("pool.busy", pools):
        edge = edges[p["service"], p["destination"], p["protocol"]]
        i = round(p["start_ms"] / width)
        edge["busy"][i] = max(edge["busy"][i], p["max"])
        edge["full"][i] = max(edge["full"][i], p["at_capacity_ms"])
        edge["touch"][i] = max(edge["touch"][i], p["transition_peak"] or 0)
    if any(e["pool"]["queue_capacity"] for e in graph["edges"]):
        for p in points("pool.waiting", pools):
            edge = edges[p["service"], p["destination"], p["protocol"]]
            i = round(p["start_ms"] / width)
            edge["waiting"][i] = max(edge["waiting"][i], p["max"])

    return Motion(
        width=width,
        duration=duration,
        rows=list(rows.values()),
        edges=list(edges.values()),
        requests=requests,
        failedRequests=failed,
    )
