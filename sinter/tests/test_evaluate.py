import json
from pathlib import Path

import numpy as np
import pytest

from evaluate_congestion import binary_metrics, dice_score, indices_from_split_for_eval


def test_perfect_prediction_has_unit_scores():
    target = np.zeros((1, 8, 8), dtype=np.float32)
    target[:, 2:6, 2:6] = 1.0

    metrics = binary_metrics(target, target)

    assert metrics["dice"] == pytest.approx(1.0)
    assert metrics["iou"] == pytest.approx(1.0)
    assert metrics["precision"] == pytest.approx(1.0)
    assert metrics["recall"] == pytest.approx(1.0)


def test_all_empty_prediction_has_zero_recall_and_zero_dice():
    target = np.zeros((1, 8, 8), dtype=np.float32)
    target[:, 1:3, 1:3] = 1.0

    metrics = binary_metrics(np.zeros_like(target), target)

    assert metrics["recall"] == 0.0
    assert metrics["dice"] == 0.0
    assert metrics["iou"] == 0.0
    assert metrics["precision"] == 0.0


def test_soft_dice_matches_the_known_value():
    probs = np.array([[[1.0, 0.0], [0.0, 0.0]]], dtype=np.float32)
    target = np.array([[[1.0, 1.0], [0.0, 0.0]]], dtype=np.float32)

    assert dice_score(probs, target) == pytest.approx(2.0 / 3.0)


def test_stratum_name_uses_the_density_bins():
    from evaluate_congestion import stratum_name

    assert stratum_name(0.005) == "<1%"
    assert stratum_name(0.015) == "1-2%"
    assert stratum_name(0.03) == "2-5%"
    assert stratum_name(0.07) == "5-10%"
    assert stratum_name(0.15) == ">=10%"


def test_split_rejects_a_hash_mismatch(tmp_path):
    data = tmp_path / "data"
    data.mkdir()
    x = np.zeros((3, 256, 256), dtype=np.float32)
    y = np.zeros((1, 256, 256), dtype=np.float32)
    y[:, :20, :20] = 1.0
    np.savez(data / "a.npz", x=x, y=y)

    split = {
        "version": 1,
        "val": [{"file": "a.npz", "density": float(y.mean()), "sha1": "wrong"}],
    }
    path = tmp_path / "split.json"
    path.write_text(json.dumps(split))

    with pytest.raises(ValueError, match="hash"):
        indices_from_split_for_eval(path, data)


def test_split_rejects_a_missing_file(tmp_path):
    data = tmp_path / "data"
    data.mkdir()
    split = {
        "version": 1,
        "val": [{"file": "missing.npz", "density": 0.05, "sha1": "whatever"}],
    }
    path = tmp_path / "split.json"
    path.write_text(json.dumps(split))

    with pytest.raises(ValueError, match="missing.npz"):
        indices_from_split_for_eval(path, data)


def test_evaluate_runs_batch_one_on_two_boards(tmp_path):
    from model import CongestionUNet
    from train_congestion import export_onnx, sample_digest

    data = tmp_path / "data"
    data.mkdir()
    val = []
    for i in range(2):
        x = np.random.default_rng(i).random((3, 256, 256), dtype=np.float32)
        y = np.zeros((1, 256, 256), dtype=np.float32)
        y[:, 10:40, 10:40] = 1.0
        np.savez(data / f"board_{i}.npz", x=x, y=y)
        val.append(
            {
                "file": f"board_{i}.npz",
                "density": float(y.mean()),
                "sha1": sample_digest(x, y),
            }
        )

    onnx_path = tmp_path / "tiny.onnx"
    export_onnx(CongestionUNet(), onnx_path, np.zeros((1, 3, 256, 256), dtype=np.float32))
    split_path = tmp_path / "split.json"
    split_path.write_text(json.dumps({"version": 1, "val": val}))

    from evaluate_congestion import evaluate

    report = evaluate(onnx_path, data, split_path)

    assert report["boards"] == 2
    assert "global" in report and "strata" in report
