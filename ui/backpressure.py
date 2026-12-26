"""Replay license issuance during a rolling slowdown of regional rights databases."""

import json

from broadcast import broadcast


def backpressure() -> dict[str, str]:
    """Keep the live final's arrivals and journeys unchanged across all 16 markets."""
    docs = broadcast(96)
    scene = json.loads(docs["scene"])
    for actor in scene["actors"]:
        # Both issuers share the 96 PostgreSQL sessions. Connected queries
        # can wait for a worker even when the pool has acquired a lease.
        if actor["type"] == "postgres":
            actor.update(workers=72, queue={"capacity": 32, "discipline": "fifo"})
        elif actor["name"].endswith(("_web", "_tv")):
            actor.update(workers=64, queue={"capacity": 24, "discipline": "fifo"})
            actor["connections"][0]["pool"].update(
                queue_capacity=24, discipline="fifo", acquire_timeout_ms=5
            )
        for connection in actor.get("connections", []):
            connection["propagate_deadline"] = True

    scenarios = json.loads(docs["scenarios"])
    case = scenarios["scenarios"][0]
    case["name"] = "rights_rollout"
    case["duration"] = "100000ms"
    case["events"] = []
    # Apply the same read penalty five seconds apart. Each pair specifies
    # the phase duration in seconds and the extra latency in milliseconds.
    phases = [(4, 2), (6, 3), (8, 5), (5, 3), (4, 1)]
    for i, market in enumerate(("nyc", "bos", "iad", "yyz", "atl")):
        start = 22 + i * 5
        for seconds, extra in phases:
            case["events"].append(
                {
                    "at": f"{start * 1000}ms",
                    "target": market + "_rights",
                    "duration": f"{seconds * 1000}ms",
                    "extra_ms": extra,
                }
            )
            start += seconds
    docs["scene"] = json.dumps(scene, separators=(",", ":"))
    docs["scenarios"] = json.dumps(scenarios, separators=(",", ":"))
    return docs
