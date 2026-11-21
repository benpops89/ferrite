"""The contract between sinter and ferrite, end to end at the artifact level."""

import sys
from pathlib import Path

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

GRID = 256
RUST_GRID = Path(__file__).resolve().parents[2] / "ferrite" / "src" / "raster.rs"


def test_rust_and_python_agree_on_the_grid_size():
    """Zero train/serve skew starts with one number meaning the same thing."""
    source = RUST_GRID.read_text()
    assert f"GRID_SIZE: usize = {GRID}" in source, "ferrite's GRID_SIZE drifted from sinter's"


def test_npz_contract_round_trips_through_the_trainer(tmp_path):
    from train_congestion import export_onnx, load_dataset

    rng = np.random.default_rng(0)
    x = rng.random((3, GRID, GRID), dtype=np.float32)
    y = (rng.random((1, GRID, GRID)) > 0.5).astype(np.float32)
    np.savez(tmp_path / "sample.npz", x=x, y=y)

    xs, ys = load_dataset(tmp_path)
    assert xs.shape == (1, 3, GRID, GRID)
    assert ys.shape == (1, 1, GRID, GRID)

    import torch

    from model import CongestionUNet

    torch.manual_seed(0)
    model = CongestionUNet().eval()
    out = export_onnx(model, tmp_path / "m.onnx", xs)

    import onnx

    proto = onnx.load(str(out))
    assert proto.graph.input[0].name == "board_grid"
    assert proto.graph.output[0].name == "congestion_logits"
    dims = [d.dim_value for d in proto.graph.input[0].type.tensor_type.shape.dim]
    assert dims == [1, 3, GRID, GRID]
    assert proto.opset_import[0].version == 17


def test_committed_parity_fixture_is_a_matching_pair():
    """The Rust test compares these two files, so they must stay in step."""
    fixtures = Path(__file__).resolve().parents[2] / "ferrite" / "tests" / "fixtures"
    onnx_file = fixtures / "congestion_tiny.onnx"
    assert onnx_file.exists(), "missing the Rust parity fixture"

    inputs = np.fromfile(fixtures / "tiny_input.bin", dtype=np.float32)
    expected = np.fromfile(fixtures / "tiny_expected.bin", dtype=np.float32)
    assert inputs.size == 3 * GRID * GRID
    assert expected.size == GRID * GRID


@pytest.mark.parametrize("bad_shape", [(3, 128, 128), (3, 256, 128), (4, 256, 256)])
def test_trainer_refuses_off_contract_samples(tmp_path, bad_shape):
    from train_congestion import load_dataset

    np.savez(
        tmp_path / "bad.npz",
        x=np.zeros(bad_shape, np.float32),
        y=np.zeros((1, GRID, GRID), np.float32),
    )
    with pytest.raises(ValueError, match="256"):
        load_dataset(tmp_path)
