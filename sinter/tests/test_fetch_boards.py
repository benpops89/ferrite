import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from fetch_boards import extract_pcb_files, write_boards  # noqa: E402

def board_text(nets: int = 200) -> str:
    """A payload shaped like a real board, long enough to pass the size filter."""
    body = " ".join(f'(net {i} "N{i}")' for i in range(1, nets))
    return f"(kicad_pcb (version 20240108) (generator pcbnew) {body} )"


ROW = {
    "name": "someone/esp32-board",
    "pcb_files": [board_text()],
    "schematic": "(kicad_sch ...)",
}

ROW_TWO_PCBS = {
    "name": "someone/two-boards",
    "pcb_files": [board_text(220), board_text(240)],
}

ROW_WITHOUT_PCB = {"name": "someone/schematic-only", "pcb_files": []}

ROW_WITH_JUNK = {
    "name": "someone/junk",
    "pcb_files": ["<html>not a board</html>"],
}


def test_extract_keeps_one_board_per_row():
    boards = extract_pcb_files([ROW, ROW_TWO_PCBS])
    assert len(boards) == 2
    assert boards[0].startswith("(kicad_pcb")


def test_rows_without_a_pcb_are_skipped():
    assert extract_pcb_files([ROW_WITHOUT_PCB]) == []


def test_non_sexp_payloads_are_rejected():
    assert extract_pcb_files([ROW_WITH_JUNK]) == []


def test_write_boards_uses_stable_names(tmp_path):
    written = write_boards(extract_pcb_files([ROW, ROW_TWO_PCBS]), tmp_path, start_index=0)
    names = sorted(p.name for p in written)
    assert names == ["board_000_000.kicad_pcb", "board_001_000.kicad_pcb"]
    assert all(p.read_text().startswith("(kicad_pcb") for p in written)


def test_write_boards_respects_the_limit(tmp_path):
    written = write_boards(
        extract_pcb_files([ROW, ROW_TWO_PCBS]), tmp_path, start_index=0, max_boards=1
    )
    assert len(written) == 1


def test_names_are_deterministic_across_runs(tmp_path):
    boards = extract_pcb_files([ROW, ROW_TWO_PCBS])
    first = [p.name for p in write_boards(boards, tmp_path / "a")]
    second = [p.name for p in write_boards(boards, tmp_path / "b")]
    assert first == second
