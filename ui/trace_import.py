"""Extract identifiable interservice calls from one local Alibaba v2022 CallGraph shard.

The source logs remote calls at both ends. Retain the earliest start and the
longest observed response for each unambiguous (trace, RPC) pair. These are
summaries of observations and do not imply a complete trace or a request rate.
"""

import argparse
import csv
import gzip
import math
import re
import tarfile
from dataclasses import dataclass
from pathlib import Path
from typing import BinaryIO, NamedTuple

HEADER = b"timestamp,traceid,service,rpc_id,rpctype,um,uminstanceid,interface,dm,dminstanceid,rt"
MODES = {"rpc", "http", "mc", "mq", "db"}
MS = re.compile(r"MS_[0-9]+")


class Call(NamedTuple):
    tid: str
    idx: str
    u: str
    d: str
    mode: str
    iface: str
    t: int
    ms: int | float
    nobs: int


@dataclass
class Extract:
    calls: list[Call]
    malformed: int
    unresolved: int
    ambiguous: int
    ambiguous_observations: int


def read_calls(source: BinaryIO, service: str) -> Extract:
    if source.readline().rstrip(b"\r\n") != HEADER:
        raise ValueError("Expected the Alibaba v2022 CallGraph CSV header")
    # Each source record occupies one line. Avoid parsing millions of rows
    # for other online services. Check the actual service field below.
    token = service.encode("ascii")
    groups: dict[tuple[str, str], Call] = {}
    conflicts: set[tuple[str, str]] = set()
    malformed = unresolved = 0
    for line in source:
        if token not in line:
            continue
        fields = next(csv.reader([line.decode("utf-8")], strict=True))
        if len(fields) < 3 or fields[2] != service:
            continue
        if len(fields) != 11:
            malformed += 1
            continue
        stamp, tid, _, idx, mode, u, _, iface, d, _, rt = fields
        if not MS.fullmatch(u) or not MS.fullmatch(d) or u == d or mode not in MODES:
            unresolved += 1
            continue
        try:
            t, ms = int(stamp), float(rt)
        except ValueError:
            malformed += 1
            continue
        if (
            t < 0
            or not math.isfinite(ms)
            or ms < 0
            or not re.fullmatch(r"T_[0-9]+", tid)
            or not re.fullmatch(r"[0-9]+(?:\.[0-9]+)*", idx)
            or not iface
        ):
            malformed += 1
            continue
        key = tid, idx
        call = Call(
            tid, idx, u, d, mode, iface, t, int(ms) if ms.is_integer() else ms, 1
        )
        old = groups.get(key)
        if old is None:
            groups[key] = call
        else:
            if (old.u, old.d, old.mode, old.iface) != (u, d, mode, iface):
                conflicts.add(key)
            groups[key] = old._replace(
                t=min(old.t, t), ms=max(old.ms, call.ms), nobs=old.nobs + 1
            )
    excluded = sum(groups.pop(key).nobs for key in conflicts)
    calls = list(groups.values())
    if not calls:
        raise ValueError(f"No usable interservice calls for {service}")
    calls.sort(key=lambda c: (c.t, c.tid, c.idx))
    return Extract(calls, malformed, unresolved, len(conflicts), excluded)


def extract(path: Path, service: str) -> Extract:
    if not re.fullmatch(r"S_[0-9]+", service):
        raise ValueError("Expected an online service ID such as S_78126003")
    if path.suffix == ".csv":
        with path.open("rb") as source:
            return read_calls(source, service)
    # Read the one CSV in place. Never unpack files into the working tree.
    with (
        gzip.open(path, "rb") as stream,
        tarfile.open(fileobj=stream, mode="r|") as archive,
    ):
        member = archive.next()
        if member is None or not member.isfile() or not member.name.endswith(".csv"):
            raise ValueError("Expected a single CSV in the CallGraph archive")
        with archive.extractfile(member) as source:
            result = read_calls(source, service)
        if archive.next() is not None:
            raise ValueError("Expected a single CSV in the CallGraph archive")
        while stream.read(65536):
            pass  # Validate the gzip trailer before writing any output.
        return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "source", type=Path, help="CallGraph_0.csv or CallGraph_0.tar.gz"
    )
    parser.add_argument("output", type=Path, help="new local CSV path")
    parser.add_argument(
        "--service",
        default="S_78126003",
        help="online service ID (default %(default)s)",
    )
    args = parser.parse_args()
    try:
        result = extract(args.source, args.service)
        with args.output.open("x", encoding="utf-8", newline="") as out:
            writer = csv.writer(out, lineterminator="\n")
            writer.writerow(Call._fields)
            writer.writerows(result.calls)
    except FileExistsError:
        parser.error(f"{args.output} already exists")
    except (OSError, EOFError, ValueError, tarfile.TarError, csv.Error) as exc:
        parser.error(str(exc))
    print(
        f"{args.service} · {len(result.calls):,} calls from "
        f"{sum(c.nobs for c in result.calls):,} observations. Excluded "
        f"{result.unresolved:,} unresolved or self observations, "
        f"{result.malformed:,} malformed observations and "
        f"{result.ambiguous_observations:,} observations in {result.ambiguous:,} ambiguous "
        f"call ID{'s' if result.ambiguous != 1 else ''}."
    )


if __name__ == "__main__":
    main()
