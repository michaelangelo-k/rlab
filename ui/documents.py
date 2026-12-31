"""Convert RLab YAML and JSON to and from Studio's string-valued form fields."""

from __future__ import annotations

import json
import re
from decimal import Decimal
from typing import Any, ClassVar

import yaml

# Scalar types and collection shapes come from system.schema.
DOCS = ("scene", "scenarios", "invariants")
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


def decimal_text(value: Decimal) -> str:
    # Rust reads decimal millisecond lexemes. Decimal.__str__ switches to
    # exponent notation below 0.000001. Bound expansion of untrusted exponents.
    if not value.is_finite() or not -18 <= value.adjusted() <= 20:
        raise ValueError("Decimal outside the supported range.")
    text = format(value, "f")
    return text if "." in text else text + ".0"


Loader.add_constructor("tag:yaml.org,2002:float", lambda loader, node: Decimal(node.value))
Dumper.add_representer(
    Decimal,
    lambda dumper, value: dumper.represent_scalar("tag:yaml.org,2002:float", decimal_text(value)),
)


def convert(value, fields, group, path, *, writing):
    if not isinstance(value, dict):
        raise TypeError(f"{path} must be a mapping.")
    result = {}
    for key, item in value.items():
        field = fields[group].get(key)
        where = f"{path}.{key}"
        if field is None:
            raise ValueError(f"Unknown field {where}.")
        kind = field["kind"]
        if kind == "percentiles":
            if not isinstance(item, dict):
                raise TypeError(f"{where} must be a percentile map.")
            result[key] = {
                rank: scalar(duration, "decimal", f"{where}.{rank}", writing)
                for rank, duration in item.items()
            }
        elif kind in ("list", "strings"):
            if not isinstance(item, list):
                raise TypeError(f"{where} must be a list.")
            inner = {"scenarios": "scenario", "invariants": "objective"}.get(key, key)
            result[key] = [
                scalar(row, "text", where, writing)
                if kind == "strings"
                else convert(row, fields, inner, f"{where}[{i}]", writing=writing)
                for i, row in enumerate(item)
            ]
        elif kind == "object" or (kind in ("range", "delay", "rate") and isinstance(item, dict)):
            result[key] = convert(item, fields, key, where, writing=writing)
        else:
            if kind == "count_or_duration":
                kind = "text" if value.get("metric") == "latency" else "integer"
            result[key] = scalar(item, kind, where, writing)
    return result


def scalar(value, kind, path, writing):
    if value == "":
        return value
    if writing:
        if not isinstance(value, str):
            raise ValueError(f"{path} must be text in the editor.")
        if kind in ("integer", "range", "rate", "delay", "decimal") and re.fullmatch(
            r"0|[1-9][0-9]{0,19}", value
        ):
            value = int(value)
        elif kind in ("decimal", "delay") and re.fullmatch(
            r"(?:0|[1-9][0-9]*)(?:[.][0-9]+)?(?:[eE][+-]?[0-9]+)?", value
        ):
            value = Decimal(value)
        elif kind == "boolean" and value in ("true", "false"):
            value = value == "true"
    valid = {
        "text": type(value) is str,
        "boolean": type(value) is bool,
        "decimal": type(value) in (Decimal, int),
        "delay": type(value) in (Decimal, int),
    }.get(kind, type(value) is int and 0 <= value < 2**64)
    if not valid or (isinstance(value, Decimal) and not value.is_finite()):
        raise ValueError(f"{path} must be {kind}.")
    if type(value) is str:
        value.encode("utf-8")
        return value
    if writing:
        return value
    return decimal_text(value) if isinstance(value, Decimal) else str(value).lower()


def index(schema):
    return {k: {f["key"]: f for f in descriptors} for k, descriptors in schema.items()}


def compact_text(value):
    # Avoid a binary float round trip of decimal milliseconds in JSON.
    if isinstance(value, dict):
        return "{" + ",".join(json.dumps(k) + ":" + compact_text(v) for k, v in value.items()) + "}"
    if isinstance(value, list):
        return "[" + ",".join(map(compact_text, value)) + "]"
    return decimal_text(value) if isinstance(value, Decimal) else json.dumps(value, allow_nan=False)


def document(text: object, key: str) -> str:
    if not isinstance(text, str) or len(text.encode()) > 4 * 1024**2:
        raise ValueError(f"{key} must be a text document up to 4 MiB")
    return text


def check_documents(value: object) -> None:
    if not isinstance(value, dict) or value.keys() != set(DOCS):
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


def load(text: str) -> Any:
    if text.lstrip().startswith("{"):
        try:
            # Keep integers exact. Bare NaN and Infinity are plain names in YAML.
            value = json.loads(
                text,
                object_pairs_hook=_unique_mapping,
                parse_constant=str,
                parse_float=Decimal,
            )
        except json.JSONDecodeError:
            pass  # Flow-style YAML can start with the same opening brace.
        except RecursionError as error:
            raise ValueError(SIZE_ERROR) from error
        else:
            _json_budget(value)
            return value
    return yaml.load(text, Loader=Loader)


def parse(docs: dict[str, str], schema) -> dict[str, Any]:
    check_documents(docs)
    result = {}
    for key in DOCS:
        try:
            source = load(document(docs[key], key))
            result[key] = convert(source, index(schema), key, key, writing=False)
        except (yaml.YAMLError, TypeError, ValueError) as error:
            raise ValueError(f"{key}.yaml: {error}") from error
    return result


def write(tree: dict[str, Any], schema, compact: bool = False) -> dict[str, str]:
    """Use YAML for exports and compact JSON for the simulator's temporary files."""
    check_documents(tree)
    result = {}
    for key in DOCS:
        source = convert(tree[key], index(schema), key, key, writing=True)
        if compact:
            _json_budget(source)
            text = compact_text(source)
        else:
            text = yaml.dump(source, Dumper=Dumper, sort_keys=False)
        result[key] = document(text, key)
    return result
