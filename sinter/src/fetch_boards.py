"""Download routed .kicad_pcb boards from bshada/open-schematics.

The dataset is 317 GB of rows, but each row carries the raw PCB text in
`pcb_files`. We stream it, keep the first plausible board per row, and write
plain `.kicad_pcb` files that `ferrite export-dataset` can rasterize.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path
from typing import Any, Iterable

DATASET = "bshada/open-schematics"
SPLIT = "train"

# A real board starts with the kicad_pcb form and has a version marker.
PCB_START = re.compile(r"^\s*\(\s*kicad_pcb\b", re.IGNORECASE)
MIN_BOARD_BYTES = 2_000


def looks_like_board(text: Any) -> bool:
    if not isinstance(text, str):
        return False
    if len(text) < MIN_BOARD_BYTES:
        return False
    if not PCB_START.match(text):
        return False
    return "(version" in text


def extract_pcb_files(rows: Iterable[dict[str, Any]]) -> list[str]:
    """One board per row: the first `pcb_files` entry that is really a board."""
    boards: list[str] = []
    for row in rows:
        files = row.get("pcb_files") or []
        for candidate in files:
            if looks_like_board(candidate):
                boards.append(candidate)
                break
    return boards


def write_boards(
    boards: list[str],
    out_dir: Path,
    start_index: int = 0,
    max_boards: int | None = None,
) -> list[Path]:
    """Write boards as `board_<row>_<file>.kicad_pcb`, deterministically."""
    out_dir.mkdir(parents=True, exist_ok=True)
    written: list[Path] = []
    for offset, text in enumerate(boards):
        if max_boards is not None and len(written) >= max_boards:
            break
        index = start_index + offset
        path = out_dir / f"board_{index:03d}_000.kicad_pcb"
        path.write_text(text)
        written.append(path)
    return written


def stream_rows(limit: int | None) -> Iterable[dict[str, Any]]:
    from datasets import load_dataset  # imported lazily: heavy dependency

    dataset = load_dataset(DATASET, split=SPLIT, streaming=True)
    for index, row in enumerate(dataset):
        if limit is not None and index >= limit:
            return
        yield row


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, default=Path("boards"))
    parser.add_argument("--max-boards", type=int, default=600)
    parser.add_argument(
        "--scan-rows",
        type=int,
        default=None,
        help="stop after scanning this many dataset rows (default: until enough boards)",
    )
    args = parser.parse_args(argv)

    scanned = 0
    boards: list[str] = []
    for row in stream_rows(args.scan_rows):
        scanned += 1
        boards.extend(extract_pcb_files([row]))
        if len(boards) >= args.max_boards:
            break
        if scanned % 200 == 0:
            print(f"scanned {scanned} rows, kept {len(boards)} boards", file=sys.stderr)

    written = write_boards(boards, args.out, max_boards=args.max_boards)
    print(f"scanned {scanned} rows, wrote {len(written)} boards to {args.out}")
    return 0 if written else 1


if __name__ == "__main__":
    raise SystemExit(main())
