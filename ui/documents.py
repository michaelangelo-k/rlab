"""Convert RLab YAML and JSON to and from Studio's string-valued form fields."""

from __future__ import annotations

import json
import re
from typing import Any, ClassVar

import yaml

# These are wire types only. RLab still checks required fields, references,
# ranges and combinations. Missing fields and empty text can survive an edit.
POINTS = [{"percentile": str, "value": int}]
MEASUREMENT = {
    "boundary": str,
    "points": POINTS,
    "interpolation": str,
    "histogram": [{"value": int, "count": int}],
}
TIMING = {
    "local_work_ms": (int, {"points": POINTS, "interpolation": str}),
    "latency_ms": (int, MEASUREMENT),
}
POOL = {
    "size": int,
    "min_size": int,
    "idle_timeout_ms": int,
    "max_lifetime_ms": int,
    "idle_eviction": str,
    "reuse": str,
    "queue_capacity": int,
    "discipline": str,
    "acquire_timeout_ms": int,
}
RETRY = {
    "max_attempts": int,
    "backoff": str,
    "initial_delay_ms": int,
    "max_delay_ms": int,
    "jitter": str,
}
LINK = {
    "target": str,
    "protocol": str,
    "timeout_ms": int,
    "pool": POOL,
    "retry": RETRY,
    "balance": str,
    "network_ms": (int, {"points": POINTS}),
    "dns_ttl_ms": int,
    "propagate_deadline": bool,
    "cancel_ms": int,
}
ACTOR = {
    "type": str,
    "name": str,
    "replicas": (int, {"min": int, "max": int}),
    "workers": int,
    "queue": {"capacity": int, "discipline": str},
    "max_connections": int,
    "routes": [
        {
            "endpoint_name": str,
            "protocol": str,
            "response_class": str,
            **TIMING,
            "on_disconnect": str,
        }
    ],
    "operations": [
        {
            "operation_name": str,
            "protocol": str,
            **TIMING,
            "on_disconnect": str,
        }
    ],
    "connections": [LINK],
}
CALL = {
    "target": str,
    "id": str,
    "after": [str],
    "count": int,
    "probability_ppm": int,
}
STREAM = {
    "journey": str,
    "rps": (int, {"window": str, "points": POINTS}),
    "deadline_ms": int,
    "start": str,
    "duration": str,
}
EVENT = {
    "target": str,
    "at": str,
    "duration": str,
    "unavailable_replicas": int,
    "latency_multiplier": int,
    "extra_ms": int,
    "workers": int,
}
SCENARIO = {
    "name": str,
    "duration": str,
    "seed": int,
    "workload": [STREAM],
    "journeys": [{"entry": str, "alias": str, "calls": [CALL]}],
    "events": [EVENT],
}
RULE = {
    "name": str,
    "target": str,
    "metric": str,
    "window": str,
    "min": str,
    "max": str,
    "percentile": int,
    "min_samples": int,
}
SCHEMA = {
    "scene": {"actors": [ACTOR]},
    "scenarios": {
        "calibration": {
            "baseline": str,
            "seeds": [int],
            "lead_percent": [int],
            "correlation": [str],
        },
        "scenarios": [SCENARIO],
    },
    "invariants": {"invariants": [RULE]},
}
DOCS = tuple(SCHEMA)
# Count mapping keys as well as values and containers. At the 4,096-route
# limit, 20 latency points per route alone use 409,600 nodes. The editor
# also bounds depth and the engine's 4 MiB limit still applies per file.
MAX_NODES = 512_000
MAX_DEPTH = 16
SIZE_ERROR = "This document is too deeply nested or too large for the form editor."


class Loader(yaml.SafeLoader):
    # PyYAML normally reads on/off as booleans, 010 as octal and dates as
    # timestamps. All of these can be names in RLab.
    yaml_implicit_resolvers: ClassVar[dict] = {}
    depth = 0
    nodes = 0

    def compose_node(self, parent, index):
        event = self.peek_event()
        if event.anchor is not None or event.tag is not None:
            raise ValueError("The form editor does not support YAML anchors, aliases or tags.")
        self.nodes += 1
        self.depth += 1
        if self.depth > MAX_DEPTH or self.nodes > MAX_NODES:
            raise ValueError(SIZE_ERROR)
        node = super().compose_node(parent, index)
        self.depth -= 1
        return node

    def construct_mapping(self, node, deep=False):
        result = {}
        for key_node, value_node in node.value:
            key = self.construct_object(key_node)
            if not isinstance(key, str):
                raise TypeError("YAML keys must be strings.")
            if key in result:
                raise ValueError(f"Duplicate key {key!r} at line {key_node.start_mark.line + 1}.")
            result[key] = self.construct_object(value_node, deep=deep)
        return result


class Dumper(yaml.SafeDumper):
    """Also quote strings RLab would read as numbers, such as 0o7 or 1e4."""

    nodes = 0

    def represent_data(self, data):
        self.nodes += 1
        if self.nodes > MAX_NODES:
            raise ValueError("This document is too large for the form editor.")
        return super().represent_data(data)


for tag, pattern in {
    "null": r"(?:~|null|Null|NULL|)",
    "bool": r"(?:true|True|TRUE|false|False|FALSE)",
    "int": r"[-+]?(?:0|[1-9][0-9]*|0x[0-9a-fA-F]+|0o[0-7]+|0b[01]+)",
    "float": (
        r"[-+]?(?:(?:[0-9]+\.[0-9]*|\.[0-9]+)(?:[eE][-+]?[0-9]+)?"
        r"|[0-9]+[eE][-+]?[0-9]+|\.(?:inf|Inf|INF))|\.(?:nan|NaN|NAN)"
    ),
}.items():
    for codec in (Loader, Dumper):
        codec.add_implicit_resolver(
            f"tag:yaml.org,2002:{tag}", re.compile(rf"(?:{pattern})\Z"), None
        )


def convert(value: Any, shape: Any, path: str, *, writing: bool) -> Any:
    if isinstance(shape, tuple):
        shape = shape[1] if isinstance(value, dict) else shape[0]
    if isinstance(shape, list):
        if not isinstance(value, list):
            raise TypeError(f"{path} must be a list.")
        return [
            convert(item, shape[0], f"{path}[{i}]", writing=writing) for i, item in enumerate(value)
        ]
    if isinstance(shape, dict):
        if not isinstance(value, dict):
            raise TypeError(f"{path} must be a mapping.")
        if shape is ACTOR and value.get("type") not in (
            None,
            "",
            "service",
            "postgres",
        ):
            raise ValueError(f"{path}.type must be service or postgres.")
        result = {}
        for key, item in value.items():
            field = shape.get(key)
            if shape is MEASUREMENT and re.fullmatch(r"p[0-9]{1,3}(?:\.[0-9]{1,4})?", key):
                field = int
            if field is None:
                raise ValueError(f"Unknown field {path}.{key}.")
            if shape is RULE and key == "max" and value.get("metric") in ("attempts", "failures"):
                field = int
            result[key] = convert(item, field, f"{path}.{key}", writing=writing)
        return result
    if value == "":
        return value
    if writing:
        if not isinstance(value, str):
            raise ValueError(f"{path} must be text in the editor.")
        if shape is int and re.fullmatch(r"0|[1-9][0-9]{0,19}", value):
            value = int(value)
        elif shape is bool and value in ("true", "false"):
            value = value == "true"
    if type(value) is not shape or (shape is int and not 0 <= value < 2**64):
        expected = {
            str: "text",
            int: "an unsigned 64-bit integer",
            bool: "true or false",
        }
        raise ValueError(f"{path} must be {expected[shape]}.")
    if shape is str:
        # A YAML escape or JSON string can contain isolated UTF-16 surrogates.
        # RLab requires UTF-8. Reject them before a browser can replace them.
        value.encode("utf-8")
        return value
    if writing:
        return value
    return str(value).lower()


def document(text: object, key: str) -> str:
    if not isinstance(text, str) or len(text.encode()) > 4 * 1024**2:
        raise ValueError(f"{key} must be a text document up to 4 MiB")
    return text


def check_documents(value: object) -> None:
    if not isinstance(value, dict) or value.keys() != SCHEMA.keys():
        raise ValueError("Provide the scene, scenarios and invariants documents.")


def _unique_mapping(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"Duplicate key {key!r}.")
        result[key] = value
    return result


def _json_budget(value: Any, remaining: int = MAX_NODES, depth: int = 1) -> int:
    """Apply the YAML composer's bounds to JSON, including object keys."""
    remaining -= 1
    if remaining < 0 or depth > MAX_DEPTH:
        raise ValueError(SIZE_ERROR)
    if isinstance(value, dict):
        remaining -= len(value)
        value = value.values()
    elif not isinstance(value, list):
        return remaining
    for item in value:
        remaining = _json_budget(item, remaining, depth + 1)
    return remaining


def _load(text: str) -> Any:
    if text.lstrip().startswith("{"):
        try:
            # Keep integers exact. Bare NaN and Infinity are plain names in YAML.
            value = json.loads(text, object_pairs_hook=_unique_mapping, parse_constant=str)
        except json.JSONDecodeError:
            pass  # Flow-style YAML can start with the same opening brace.
        except RecursionError as error:
            raise ValueError(SIZE_ERROR) from error
        else:
            _json_budget(value)
            return value
    return yaml.load(text, Loader=Loader)


def parse(docs: dict[str, str]) -> dict[str, Any]:
    check_documents(docs)
    result = {}
    for key in DOCS:
        try:
            source = _load(document(docs[key], key))
            result[key] = convert(source, SCHEMA[key], key, writing=False)
        except (yaml.YAMLError, TypeError, ValueError) as error:
            raise ValueError(f"{key}.yaml: {error}") from error
    return result


def write(tree: dict[str, Any], compact: bool = False) -> dict[str, str]:
    """Use YAML for exports and compact JSON for the simulator's temporary files."""
    check_documents(tree)
    result = {}
    for key in DOCS:
        source = convert(tree[key], SCHEMA[key], key, writing=True)
        if compact:
            _json_budget(source)
            text = json.dumps(source, separators=(",", ":"), allow_nan=False)
        else:
            text = yaml.dump(source, Dumper=Dumper, sort_keys=False)
        result[key] = document(text, key)
    return result
