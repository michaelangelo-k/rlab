"""Create a reusable Grandstand study. Each recording embeds its editable inputs."""

from __future__ import annotations

import argparse
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

from grandstand import streaming, tickets

CASES = (
    ("Streaming · Baseline", streaming, True),
    ("Streaming · Slow rights checks", streaming, False),
    ("Tickets · Baseline", tickets, True),
    ("Tickets · Slow seat writes", tickets, False),
)


def save(binary: Path, folder: Path) -> None:
    folder.mkdir(parents=True, exist_ok=False)
    for title, model, healthy in CASES:
        print(f"Simulating {title}…", flush=True)
        with TemporaryDirectory(dir=folder) as temp:
            paths = []
            docs = model(healthy)
            for name in ("scene", "scenarios", "invariants"):
                path = Path(temp, name + ".json")
                path.write_text(docs[name])
                paths.append(path)
            record = Path(temp, "run.rlab")
            detailed = model is tickets
            command = [
                binary,
                "run",
                *paths,
                "--record",
                record,
                "--mode",
                "detailed" if detailed else "replay",
                "--bucket",
                "20ms" if detailed else "1s",
                "--checkpoint",
                "100ms" if detailed else "1s",
                "--json",
            ]
            result = subprocess.run(command, check=False, stdout=subprocess.DEVNULL)
            # The incident should violate invariants. A healthy run should pass.
            if result.returncode != (0 if healthy else 1):
                raise RuntimeError(f"Unexpected result for {title} (exit {result.returncode})")
            record.rename(folder / (title + ".rlab"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="A new directory for the four recordings")
    parser.add_argument(
        "--binary", type=Path, default=Path(__file__).resolve().parents[1] / "target/release/rlab"
    )
    args = parser.parse_args()
    save(args.binary, args.folder)
