"""Exchange during a simultaneous catalog slowdown in four eastern markets."""

import json

from exchange import exchange


def cascade() -> dict[str, str]:
    docs = exchange()
    scene = json.loads(docs["scene"])
    traffic = json.loads(docs["scenarios"])
    for actor in scene["actors"]:
        # Fix the adjustable lookup deployment at the ordinary two replicas.
        if actor["name"] == "nyc_lookup":
            actor["replicas"] = 2
        if actor["name"].endswith("_catalog"):
            # A total of 40 connected clients can execute or wait for a worker.
            actor["workers"] = 16
            actor["queue"] = {"capacity": 24, "discipline": "fifo"}
        for client in actor.get("connections", []):
            if client["target"].endswith("_catalog"):
                client["pool"].update(queue_capacity=4, acquire_timeout_ms=12)
    case = traffic["scenarios"][0]
    case["name"] = "catalog_slowdown"
    case["events"] = [
        {"target": market + "_catalog", "at": "600ms", "duration": "800ms", "extra_ms": 18}
        for market in ("bos", "iad", "nyc", "yyz")
    ]
    docs["scene"] = json.dumps(scene, separators=(",", ":"))
    docs["scenarios"] = json.dumps(traffic, separators=(",", ":"))
    return docs
