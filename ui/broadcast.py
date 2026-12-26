"""A live sports broadcast. Only license requests go through an issuer to PostgreSQL."""

import json

CITIES = [
    "atl",
    "bos",
    "chi",
    "dal",
    "den",
    "fra",
    "iad",
    "lax",
    "lon",
    "mia",
    "nyc",
    "phx",
    "sea",
    "sfo",
    "slc",
    "yyz",
]
RATES = {
    "video": 16000,
    "audio": 8000,
    "playlist": 4000,
    "captions": 4000,
    "guide": 3000,
    "thumbnail": 2000,
    "heartbeat": 2000,
    "license": 1000,
}


def broadcast(cap: int = 64) -> dict[str, str]:
    actors, workload, journeys, rules = [], [], [], []

    def service(name: str, dst: str, routes: list[str], db: bool = False):
        actors.append(
            {
                "name": name,
                "type": "service",
                "workers": 128,
                "replicas": 1,
                "routes": [
                    {"endpoint_name": op, "protocol": "http1", "local_work_ms": 1} for op in routes
                ],
                "connections": [
                    {
                        "target": dst,
                        "protocol": "postgres_simple" if db else "http1",
                        "timeout_ms": 10 if db else 15,
                        "pool": {"size": 48 if db else 16},
                    }
                ],
            }
        )
        for op in routes:
            entry = name + "." + op
            journeys.append(
                {
                    "entry": entry,
                    "calls": [{"target": dst + (".read" if db else ".issue")}]
                    if db or op == "license"
                    else [],
                }
            )
            rules.append(
                {
                    "name": entry + ".availability",
                    "target": entry,
                    "metric": "success_rate",
                    "min": "99.9%",
                    "window": "10s",
                }
            )
            if not db:
                workload.append({"journey": entry, "rps": RATES[op]})

    for market in CITIES:
        store = market + "_rights"
        for i in range(16):
            service(
                f"{market}_edge_{i + 1:02d}", market + ("_web" if i < 8 else "_tv"), list(RATES)
            )
        for group in ["web", "tv"]:
            service(market + "_" + group, store, ["issue"], True)
        actors.append(
            {
                "name": store,
                "type": "postgres",
                "workers": 112,
                "max_connections": cap if market == "nyc" else 96,
                "operations": [
                    {"operation_name": "read", "protocol": "postgres_simple", "local_work_ms": 2}
                ],
            }
        )
    case = {
        "name": "live_final",
        "seed": 3207,
        "duration": "100s",
        "workload": workload,
        "journeys": journeys,
        "events": [{"at": "40s", "target": "nyc_rights", "duration": "2s", "extra_ms": 3}],
    }
    docs = {
        "scene": {"actors": actors},
        "scenarios": {"scenarios": [case]},
        "invariants": {"invariants": rules},
    }
    return {k: json.dumps(v, separators=(",", ":")) for k, v in docs.items()}
