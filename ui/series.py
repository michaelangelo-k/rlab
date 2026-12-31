"""Batch caller-visible outcomes from the stored buckets of a Studio recording."""

from __future__ import annotations

import math
from collections.abc import Iterator
from decimal import Decimal
from typing import TYPE_CHECKING, TypedDict

if TYPE_CHECKING:
    from bridge import Object, Workspace


class Row(TypedDict):
    name: str
    calls: list[int]
    failed: list[int]


class Series(TypedDict):
    width: float
    duration: float
    rows: list[Row]


def _points(
    workspace: Workspace, path: str, statuses: dict[str, int], bounds: dict[str, int]
) -> Iterator[Object]:
    # Release the decoded page before fetching the next one.
    queries = [
        ("metrics.query", dict(metric="route.rps", status=status, **bounds)) for status in statuses
    ]
    for result in workspace.exchange(("recording.open", {"path": path}), *queries)[1:]:
        yield from result["data"]["points"]


def bucket_count(duration: float, width: float) -> int:
    # Use the decimal values returned by Rust. Rounding the binary float
    # quotient up can invent a last bucket at an exact boundary.
    return math.ceil(Decimal(str(duration)) / Decimal(str(width)))


def series(workspace: Workspace, key: int) -> Series:
    run = workspace.runs[key]
    duration = run["meta"]["end_ms"]  # Include replies after the last arrival.
    bucket = run["meta"]["bucket_ms"]
    contents = workspace.contents(key)
    nodes = contents["graph"]["nodes"]
    report = contents["report"]["routes"]

    # route.rps emits one point per matching route and status, even for
    # idle routes. Skip empty HTTP redirect series when no route can redirect.
    http = sum(d["protocol"] == "http1" for n in nodes for d in n["declarations"])
    statuses = {"2xx": http}
    actors = contents["resolved"]["actors"]
    if any(
        route.get("response_class") == "3xx"
        for actor in actors
        for route in actor.get("routes", [])
    ):
        statuses["3xx"] = http
    if len(report) > http:
        statuses["ok"] = len(report) - http
    if any(r["failures"] for r in report.values()):
        statuses["failed"] = len(report)
    # Keep the native 180 samples plus a short drain at full resolution.
    native = bucket_count(duration, bucket)
    width = bucket if native <= 200 else round(math.ceil(native / 180) * bucket, 9)
    bins = bucket_count(duration, width)
    rows = {n["id"]: Row(name=n["id"], calls=[0] * bins, failed=[0] * bins) for n in nodes}

    # Stay below the API's 100,000-point limit and bound JSON decoding
    # across all statuses. Only the very last bucket may be short.
    page_bins = max(1, 60_000 // sum(statuses.values()))
    for start in range(0, bins, page_bins):
        bounds = {
            "from_ms": round(start * width, 9),
            **(
                {"to_ms": round((start + page_bins) * width, 9)} if start + page_bins < bins else {}
            ),
            "bucket_ms": width,
        }
        for point in _points(workspace, run["path"], statuses, bounds):
            row = rows[point["service"]]
            i = round(point["start_ms"] / width)
            row["calls"][i] += point["count"]
            if point["status"] == "failed":
                row["failed"][i] += point["count"]

    for node in nodes:
        row = rows[node["id"]]
        for field, metric in (("calls", "completed"), ("failed", "failures")):
            if sum(row[field]) != sum(report[route][metric] for route in node["routes"]):
                raise ValueError(f"Recorded {field} disagree with the report for {node['id']}.")
    return Series(width=width, duration=duration, rows=list(rows.values()))
