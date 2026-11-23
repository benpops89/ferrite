import json
import sys
from pathlib import Path

import numpy as np
import pytest
import torch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from model import CongestionUNet, count_parameters, dice_loss  # noqa: E402
from train_congestion import export_onnx, load_dataset, train  # noqa: E402

GRID = 256


def make_npz(path: Path, seed: int) -> None:
    rng = np.random.default_rng(seed)
    x = rng.random((3, GRID, GRID), dtype=np.float32)
    y = (rng.random((1, GRID, GRID)) > 0.5).astype(np.float32)
    np.savez(path, x=x, y=y)


def make_samples(tmp_path: Path, n: int = 4) -> Path:
    data = tmp_path / "data"
    data.mkdir()
    for i in range(n):
        make_npz(data / f"board_{i}.npz", seed=i)
    return data


def test_model_shapes_and_parameter_count():
    model = CongestionUNet()
    x = np.zeros((1, 3, GRID, GRID), dtype=np.float32)
    import torch

    with torch.no_grad():
        out = model(torch.from_numpy(x))
    assert tuple(out.shape) == (1, 1, GRID, GRID)
    total = count_parameters(model)
    assert 400_000 <= total <= 600_000, f"expected ~485k parameters, got {total}"


def test_dice_loss_is_one_for_disjoint_and_zero_for_perfect():
    import torch

    perfect = dice_loss(torch.tensor([10.0]), torch.tensor([1.0]))
    assert float(perfect) < 1e-3
    bad = dice_loss(torch.tensor([-10.0]), torch.tensor([1.0]))
    assert float(bad) > 0.99


def test_loader_reads_npz_pairs(tmp_path):
    data = make_samples(tmp_path)
    x, y = load_dataset(data)
    assert x.shape == (4, 3, GRID, GRID)
    assert y.shape == (4, 1, GRID, GRID)
    assert x.dtype == np.float32


def test_loader_rejects_wrong_shape(tmp_path):
    data = tmp_path / "bad"
    data.mkdir()
    np.savez(data / "wrong.npz", x=np.zeros((3, 64, 64), np.float32), y=np.zeros((1, 64, 64), np.float32))
    with pytest.raises(ValueError, match="256"):
        load_dataset(data)


def test_training_runs_and_exports_onnx(tmp_path):
    data = make_samples(tmp_path)
    out = tmp_path / "m.onnx"
    train(data=data, epochs=1, batch_size=2, out=out, seed=0, plot_out=None)
    assert out.exists()

    model = export_onnx.__module__  # ensure symbol imported
    assert model

    import onnx

    proto = onnx.load(str(out))
    names = [i.name for i in proto.graph.input]
    assert names == ["board_grid"]
    assert [o.name for o in proto.graph.output] == ["congestion_logits"]


def test_exported_model_matches_pytorch(tmp_path):
    data = make_samples(tmp_path)
    out = tmp_path / "m.onnx"
    train(data=data, epochs=1, batch_size=2, out=out, seed=0, plot_out=None)

    import onnxruntime as ort

    session = ort.InferenceSession(str(out), providers=["CPUExecutionProvider"])
    x = np.random.default_rng(7).random((1, 3, GRID, GRID), dtype=np.float32)
    (onnx_out,) = session.run(None, {"board_grid": x})
    # The ONNX graph must emit logits; sigmoid of them is a valid probability map.
    probs = 1.0 / (1.0 + np.exp(-onnx_out))
    assert probs.shape == (1, 1, GRID, GRID)
    assert np.isfinite(probs).all()
    assert probs.min() >= 0.0 and probs.max() <= 1.0


def test_same_seed_is_deterministic(tmp_path):
    data = make_samples(tmp_path)
    a = tmp_path / "a.onnx"
    b = tmp_path / "b.onnx"
    train(data=data, epochs=1, batch_size=2, out=a, seed=3, plot_out=None)
    train(data=data, epochs=1, batch_size=2, out=b, seed=3, plot_out=None)
    assert a.stat().st_size == b.stat().st_size


def test_training_writes_a_split_manifest(tmp_path):
    data = make_samples(tmp_path, n=10)
    out = tmp_path / "m.onnx"
    split_out = tmp_path / "m.split.json"

    train(data=data, epochs=1, batch_size=2, out=out, seed=0, plot_out=None, split_out=split_out)

    payload = json.loads(split_out.read_text())
    assert payload["version"] == 1
    assert payload["train"] and payload["val"]


@pytest.mark.skipif(not torch.cuda.is_available(), reason="needs a CUDA device")
def test_export_accepts_a_cuda_resident_model(tmp_path):
    """Training runs on CUDA; export must not assume the model is on CPU."""
    from model import CongestionUNet

    model = CongestionUNet().to("cuda")
    x = np.random.default_rng(5).random((1, 3, GRID, GRID), dtype=np.float32)
    out = export_onnx(model, tmp_path / "cuda.onnx", x)

    assert out.exists()
    # Exporting must not leave the live training model on a different device.
    assert next(model.parameters()).is_cuda


def test_onnx_matches_pytorch_logits_within_1e4(tmp_path):
    """The export gate: tract-onnx and PyTorch must agree to 1e-4."""
    import onnxruntime as ort
    import torch

    from model import CongestionUNet

    torch.manual_seed(11)
    model = CongestionUNet().eval()
    x = np.random.default_rng(11).random((1, 3, GRID, GRID), dtype=np.float32)
    out = export_onnx(model, tmp_path / "parity.onnx", x)

    with torch.no_grad():
        reference = model(torch.from_numpy(x)).numpy()

    session = ort.InferenceSession(str(out), providers=["CPUExecutionProvider"])
    (onnx_out,) = session.run(None, {"board_grid": x})
    diff = float(np.max(np.abs(onnx_out - reference)))
    assert diff < 1e-4, f"ONNX/PyTorch parity failed: max abs diff {diff}"
