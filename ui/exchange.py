"""Generate a reproducible shared checkout workload. No recorded results are fixtures."""

import json

MARKETS = [
    "atl",
    "bos",
    "chi",
    "dal",
    "den",
    "iad",
    "lax",
    "mia",
    "nyc",
    "phx",
    "sea",
    "sfo",
    "slc",
    "yyz",
]
LAYERS = [
    ["web", "mobile", "kiosk", "partner"],
    ["storefront", "checkout", "delivery", "account"],
    ["offers", "basket", "fulfillment", "identity"],
    ["inventory", "pricing", "routing", "rewards"],
    ["availability", "currency", "dispatch", "membership"],
    ["lookup", "quotes", "carriers", "points"],
]
ROUTES = ["browse", "item", "search", "reserve", "submit", "confirm", "track", "return"]


def exchange():
    actors, workload, journeys, rules, events = [], [], [], [], []
    for z, market in enumerate(MARKETS):

        def local(actor, market=market):
            return market + "_" + actor

        events.append(
            {
                "target": local("inventory"),
                "at": f"{100 + z * 85}ms",
                "duration": "90ms",
                "extra_ms": 4,
            }
        )
        if market == "nyc":
            events.append(
                {"target": local("catalog"), "at": "800ms", "duration": "400ms", "extra_ms": 18}
            )
        for depth, layer in enumerate(LAYERS):
            for col, service in enumerate(layer):
                name = local(service)
                last = depth == len(LAYERS) - 1
                targets = (
                    [local("catalog" if col < 2 else "ledger")]
                    if last
                    else [local(LAYERS[depth + 1][col])]
                )
                if not last and depth in (0, 2, 4):
                    targets.append(local(LAYERS[depth + 1][(col + 1) % 4]))
                if last and col == 3:
                    targets.append(MARKETS[(z + 1) % len(MARKETS)] + "_ledger")
                links = []
                for peer in targets:
                    link = {
                        "target": peer,
                        "protocol": "postgres_simple" if last else "http1",
                        "timeout_ms": [240, 220, 94, 75, 65, 55][depth],
                        "pool": {"size": 32 if not last else 10},
                        "network_ms": 0 if last else 1 + depth % 3,
                        "balance": "least_loaded",
                        "propagate_deadline": True,
                    }
                    if last and col == 0:
                        link["pool"]["min_size"] = 8
                    links.append(link)
                replicas = 2 if last else 3
                if name == "nyc_lookup":
                    replicas = {"min": 1, "max": 4}
                actor = {
                    "name": name,
                    "type": "service",
                    "workers": 48,
                    "replicas": replicas,
                    "routes": [],
                    "connections": links,
                }
                actors.append(actor)
                for j, op in enumerate(ROUTES):
                    route = name + "." + op
                    latency = 1 + (j + depth + col) % 3
                    actor["routes"].append(
                        {"endpoint_name": op, "protocol": "http1", "local_work_ms": latency}
                    )
                    calls = [{"target": targets[0] + "." + op}]
                    if len(targets) > 1 and (j + col) % 4 == 0:
                        calls.append({"target": targets[1] + "." + op})
                        if depth == 2:
                            calls[0]["id"] = "ready"
                            calls[1]["after"] = ["ready"]
                        elif last:
                            calls[1]["probability_ppm"] = 250000
                    journeys.append({"entry": route, "calls": calls})
                    if depth == 0:
                        workload.append(
                            {
                                "journey": route,
                                "rps": 19 + (j * 11 + col * 7 + z) % 37,
                                "deadline_ms": 260,
                            }
                        )
                    rules.append(
                        {
                            "name": route + ".availability",
                            "target": route,
                            "metric": "success_rate",
                            "min": "99.9%",
                            "window": "2s",
                        }
                    )
        for db in ["catalog", "ledger"]:
            actors.append(
                {
                    "type": "postgres",
                    "name": local(db),
                    "workers": 80,
                    "max_connections": 40 if db == "catalog" else 80,
                    "operations": [
                        {
                            "operation_name": op,
                            "protocol": "postgres_simple",
                            "local_work_ms": 5 + (k % 4),
                        }
                        for k, op in enumerate(ROUTES)
                    ],
                }
            )
    case = {
        "name": "market_open",
        "seed": 8102,
        "duration": "2s",
        "workload": workload,
        "journeys": journeys,
        "events": events,
    }
    docs = {
        "scene": {"actors": actors},
        "scenarios": {"scenarios": [case]},
        "invariants": {"invariants": rules},
    }
    return {k: json.dumps(v, separators=(",", ":")) for k, v in docs.items()}
