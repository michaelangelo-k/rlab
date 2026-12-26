"""Grandstand is a fictional arena network. Its inputs reuse two Studio workloads."""

import json

from backpressure import backpressure
from cascade import cascade

_CITIES = {
    "atl": "Atlanta",
    "bos": "Boston",
    "chi": "Chicago",
    "dal": "Dallas",
    "den": "Denver",
    "fra": "Frankfurt",
    "iad": "Washington",
    "lax": "Los-Angeles",
    "lon": "London",
    "mia": "Miami",
    "nyc": "New-York",
    "phx": "Phoenix",
    "sea": "Seattle",
    "sfo": "San-Francisco",
    "slc": "Salt-Lake-City",
    "yyz": "Toronto",
}

_VIDEO = {
    "video": "Stream-Video",
    "audio": "Stream-Audio",
    "playlist": "Load-Playlist",
    "captions": "Load-Captions",
    "guide": "Show-Schedule",
    "thumbnail": "Load-Preview",
    "heartbeat": "Keep-Session-Alive",
    "license": "Request-License",
}
_STREAMING = {
    **{f"edge_{n:02d}": (f"Video-Server-{n:02d}", _VIDEO) for n in range(1, 17)},
    "web": ("Web-Licensing", {"issue": "Issue-License"}),
    "tv": ("Television-Licensing", {"issue": "Issue-License"}),
    "rights": ("Rights-Database", {"read": "Check-Rights"}),
}


_FAN = {
    "browse": "Browse-Games",
    "item": "View-Game",
    "search": "Find-Seats",
    "reserve": "Hold-Seats",
    "submit": "Buy-Tickets",
    "confirm": "Confirm-Order",
    "track": "View-Tickets",
    "return": "Refund-Tickets",
}
_TICKETS = {
    "web": ("Ticket-Site", _FAN),
    "mobile": ("Ticket-App", _FAN),
    "kiosk": ("Arena-Kiosk", _FAN),
    "partner": ("Member-Portal", _FAN),
    "storefront": (
        "Box-Office",
        {
            "browse": "List-Games",
            "item": "Show-Game",
            "search": "Search-Seats",
            "reserve": "Reserve-Seats",
            "submit": "Place-Order",
            "confirm": "Check-Order",
            "track": "List-Tickets",
            "return": "Return-Tickets",
        },
    ),
    "checkout": (
        "Checkout",
        {
            "browse": "List-Prices",
            "item": "Show-Price",
            "search": "Find-Prices",
            "reserve": "Lock-Price",
            "submit": "Calculate-Total",
            "confirm": "Confirm-Total",
            "track": "Load-Receipt",
            "return": "Refund-Order",
        },
    ),
    "delivery": (
        "Pass-Delivery",
        {
            "browse": "List-Pass-Types",
            "item": "Show-Pass-Types",
            "search": "Find-Pass-Types",
            "reserve": "Hold-Pass",
            "submit": "Request-Pass",
            "confirm": "Confirm-Pass",
            "track": "Show-Pass",
            "return": "Cancel-Pass",
        },
    ),
    "account": (
        "Fan-Accounts",
        {
            "browse": "List-Benefits",
            "item": "Check-Access",
            "search": "Find-Benefits",
            "reserve": "Hold-Benefit",
            "submit": "Claim-Benefit",
            "confirm": "Confirm-Claim",
            "track": "View-Benefits",
            "return": "Return-Benefit",
        },
    ),
    "offers": (
        "Ticket-Offers",
        {
            "browse": "List-Offers",
            "item": "Load-Offer",
            "search": "Find-Offers",
            "reserve": "Check-Offer",
            "submit": "Accept-Offer",
            "confirm": "Confirm-Offer",
            "track": "Show-Offer",
            "return": "Cancel-Offer",
        },
    ),
    "basket": (
        "Shopping-Cart",
        {
            "browse": "List-Discounts",
            "item": "Price-Ticket",
            "search": "Find-Discounts",
            "reserve": "Hold-Quote",
            "submit": "Price-Cart",
            "confirm": "Verify-Cart",
            "track": "Show-Charges",
            "return": "Price-Return",
        },
    ),
    "fulfillment": (
        "Pass-Issuer",
        {
            "browse": "List-Formats",
            "item": "Load-Format",
            "search": "Find-Formats",
            "reserve": "Reserve-Pass",
            "submit": "Issue-Pass",
            "confirm": "Activate-Pass",
            "track": "Load-Pass",
            "return": "Revoke-Pass",
        },
    ),
    "identity": (
        "Identity-Checks",
        {
            "browse": "Identify-Fan",
            "item": "Check-Eligibility",
            "search": "Find-Member",
            "reserve": "Verify-Member",
            "submit": "Authorize-Claim",
            "confirm": "Verify-Claim",
            "track": "Check-Owner",
            "return": "Authorize-Return",
        },
    ),
    "inventory": (
        "Seat-Inventory",
        {
            "browse": "List-Sections",
            "item": "Load-Seat-Map",
            "search": "Find-Free-Seats",
            "reserve": "Check-Seats",
            "submit": "Sell-Seats",
            "confirm": "Confirm-Sale",
            "track": "Locate-Seats",
            "return": "Release-Seats",
        },
    ),
    "pricing": (
        "Ticket-Pricing",
        {
            "browse": "List-Rates",
            "item": "Load-Rate",
            "search": "Find-Rates",
            "reserve": "Quote-Seats",
            "submit": "Price-Seats",
            "confirm": "Check-Price",
            "track": "Load-Price",
            "return": "Calculate-Refund",
        },
    ),
    "routing": (
        "Delivery-Options",
        {
            "browse": "List-Options",
            "item": "Load-Option",
            "search": "Find-Options",
            "reserve": "Select-Option",
            "submit": "Set-Delivery",
            "confirm": "Confirm-Delivery",
            "track": "Track-Delivery",
            "return": "Recall-Delivery",
        },
    ),
    "rewards": (
        "Fan-Rewards",
        {
            "browse": "List-Rewards",
            "item": "Check-Presale",
            "search": "Find-Rewards",
            "reserve": "Hold-Reward",
            "submit": "Redeem-Reward",
            "confirm": "Confirm-Reward",
            "track": "Show-Rewards",
            "return": "Restore-Reward",
        },
    ),
    "availability": (
        "Hold-Manager",
        {
            "browse": "List-Open-Sections",
            "item": "Load-Holds",
            "search": "Find-Open-Seats",
            "reserve": "Create-Hold",
            "submit": "Use-Hold",
            "confirm": "Check-Sale",
            "track": "Find-Sale",
            "return": "Cancel-Sale",
        },
    ),
    "currency": (
        "Price-Calculator",
        {
            "browse": "List-Fees",
            "item": "Calculate-Fees",
            "search": "Compare-Fees",
            "reserve": "Calculate-Quote",
            "submit": "Calculate-Charge",
            "confirm": "Verify-Charge",
            "track": "Show-Fees",
            "return": "Calculate-Credit",
        },
    ),
    "dispatch": (
        "Pass-Dispatch",
        {
            "browse": "List-Channels",
            "item": "Load-Channel",
            "search": "Find-Channels",
            "reserve": "Prepare-Pass",
            "submit": "Send-Pass",
            "confirm": "Mark-Delivered",
            "track": "Check-Pass",
            "return": "Withdraw-Pass",
        },
    ),
    "membership": (
        "Membership",
        {
            "browse": "List-Tiers",
            "item": "Check-Tier",
            "search": "Find-Tier",
            "reserve": "Reserve-Points",
            "submit": "Spend-Points",
            "confirm": "Confirm-Points",
            "track": "Show-Balance",
            "return": "Restore-Points",
        },
    ),
    "lookup": (
        "Seat-Writer",
        {
            "browse": "Load-Sections",
            "item": "Read-Seat-Map",
            "search": "Query-Seats",
            "reserve": "Save-Hold",
            "submit": "Save-Sale",
            "confirm": "Verify-Sale",
            "track": "Load-Sale",
            "return": "Remove-Sale",
        },
    ),
    "quotes": (
        "Quote-Manager",
        {
            "browse": "Load-Prices",
            "item": "Load-Seat-Price",
            "search": "Find-Prices",
            "reserve": "Lock-Quote",
            "submit": "Apply-Quote",
            "confirm": "Verify-Price",
            "track": "Read-Receipt",
            "return": "Refund-Order",
        },
    ),
    "carriers": (
        "Pass-Writer",
        {
            "browse": "Read-Formats",
            "item": "Load-Format",
            "search": "Query-Formats",
            "reserve": "Save-Draft",
            "submit": "Save-Pass",
            "confirm": "Update-Pass",
            "track": "Read-Pass",
            "return": "Delete-Pass",
        },
    ),
    "points": (
        "Points-Tracker",
        {
            "browse": "Read-Tiers",
            "item": "Check-Balance",
            "search": "Query-Tiers",
            "reserve": "Save-Reservation",
            "submit": "Record-Debit",
            "confirm": "Verify-Debit",
            "track": "Read-Balance",
            "return": "Record-Credit",
        },
    ),
    "catalog": (
        "Seat-Database",
        {
            "browse": "Read-Sections",
            "item": "Read-Seat-Map",
            "search": "Search-Inventory",
            "reserve": "Insert-Hold",
            "submit": "Record-Sale",
            "confirm": "Check-Sale",
            "track": "Read-Sale",
            "return": "Reverse-Sale",
        },
    ),
    "ledger": (
        "Fan-Database",
        {
            "browse": "Read-Options",
            "item": "Read-Details",
            "search": "Search-Records",
            "reserve": "Insert-Reservation",
            "submit": "Insert-Order",
            "confirm": "Confirm-Order",
            "track": "Read-Order",
            "return": "Reverse-Order",
        },
    ),
}


def _rename(
    docs: dict[str, str],
    scenario: str,
    services: dict[str, tuple[str, dict[str, str]]],
    healthy: bool,
) -> dict[str, str]:
    """Rename declarations and references together, before the engine sees the inputs."""
    scene = json.loads(docs["scene"])
    scenarios = json.loads(docs["scenarios"])
    rules = json.loads(docs["invariants"])
    actors, routes = {}, {}
    for actor in scene["actors"]:
        old = actor["name"]
        city, _, role = old.partition("_")
        service, operations = services[role]
        actor["name"] = actors[old] = f"{_CITIES[city]}-{service}"
        for group, key in (("routes", "endpoint_name"), ("operations", "operation_name")):
            for endpoint in actor.get(group, []):
                op = endpoint[key]
                endpoint[key] = operations[op]
                routes[f"{old}.{op}"] = f"{actors[old]}.{operations[op]}"

    for actor in scene["actors"]:
        for connection in actor.get("connections", []):
            connection["target"] = actors[connection["target"]]

    case = scenarios["scenarios"][0]
    case["name"] = scenario
    if healthy:
        case["events"] = []
    for event in case["events"]:
        event["target"] = actors[event["target"]]
    for stream in case["workload"]:
        stream["journey"] = routes[stream["journey"]]
    for journey in case["journeys"]:
        journey["entry"] = routes[journey["entry"]]
        for call in journey["calls"]:
            call["target"] = routes[call["target"]]
        # Calls in a sequence refer to the preceding operation by its local name.
        steps = {c["id"]: c["target"].split(".")[1] for c in journey["calls"] if "id" in c}
        for call in journey["calls"]:
            if "id" in call:
                call["id"] = steps[call["id"]]
            if "after" in call:
                call["after"] = [steps[step] for step in call["after"]]
    for rule in rules["invariants"]:
        rule["target"] = routes[rule["target"]]
        rule["name"] = rule["target"] + ".Success-Rate"

    inputs = {"scene": scene, "scenarios": scenarios, "invariants": rules}
    return {key: json.dumps(value, separators=(",", ":")) for key, value in inputs.items()}


def streaming(healthy: bool = False) -> dict[str, str]:
    """A live final with rolling slowdowns at five rights databases."""
    return _rename(backpressure(), "Grandstand-Streaming", _STREAMING, healthy)


def tickets(healthy: bool = False) -> dict[str, str]:
    """Ticket sales during a simultaneous seat database slowdown in four cities."""
    return _rename(cascade(), "Grandstand-Tickets", _TICKETS, healthy)
