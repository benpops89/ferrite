"""Independent evaluation of the copper-density prior.

Scores a trained ONNX checkpoint on the validation half of a saved split. It is
deliberately separate from training so an old checkpoint and a retrained one can
be compared on exactly the same boards.

    python src/evaluate_congestion.py --onnx checkpoints/congestion_v1.onnx \
        --data data_repaired --split checkpoints/congestion_v1_repaired.split.json \
        --json-out checkpoints/eval.json --png-out checkpoints/eval.png
"""

from __future__ import annotations

import argparse
import json
from collections import defaultdict
from pathlib import Path

import numpy as np

from train_congestion import DENSITY_BINS, STRATUM_LABELS, read_split, sample_digest

GRID = 256


def stratum_name(density: float) -> str:
    for index, (low, high) in enumerate(DENSITY_BINS):
        if low <= density < high:
            return STRATUM_LABELS[index]
    return STRATUM_LABELS[-1]


def dice_score(probs: np.ndarray, targets: np.ndarray, eps: float = 1e-6) -> float:
    probs = np.asarray(probs, dtype=np.float64)
    targets = np.asarray(targets, dtype=np.float64)
    intersection = float((probs * targets).sum())
    return float((2.0 * intersection + eps) / (probs.sum() + targets.sum() + eps))


def binary_metrics(
    probs: np.ndarray, targets: np.ndarray, threshold: float = 0.5
) -> dict[str, float]:
    predicted = np.asarray(probs) >= threshold
    actual = np.asarray(targets) >= 0.5
    tp = float(np.logical_and(predicted, actual).sum())
    fp = float(np.logical_and(predicted, ~actual).sum())
    fn = float(np.logical_and(~predicted, actual).sum())

    def ratio(numerator: float, denominator: float) -> float:
        return numerator / denominator if denominator else 0.0

    return {
        "dice": ratio(2.0 * tp, 2.0 * tp + fp + fn),
        "iou": ratio(tp, tp + fp + fn),
        "precision": ratio(tp, tp + fp),
        "recall": ratio(tp, tp + fn),
    }


def binary_cross_entropy(probs: np.ndarray, targets: np.ndarray) -> float:
    p = np.clip(np.asarray(probs, dtype=np.float64), 1e-7, 1.0 - 1e-7)
    t = np.asarray(targets, dtype=np.float64)
    return float(-np.mean(t * np.log(p) + (1.0 - t) * np.log(1.0 - p)))


def indices_from_split_for_eval(
    split_path: Path, data_dir: Path
) -> list[tuple[Path, float]]:
    """Resolve the validation entries and refuse a missing or tampered board."""
    split = read_split(Path(split_path))
    data_dir = Path(data_dir)
    resolved: list[tuple[Path, float]] = []
    for item in split.get("val", []):
        path = data_dir / item["file"]
        if not path.exists():
            raise ValueError(f"split references missing {item['file']}")
        with np.load(path) as sample:
            x = sample["x"].astype(np.float32)
            y = sample["y"].astype(np.float32)
        if x.shape != (3, GRID, GRID) or y.shape != (1, GRID, GRID):
            raise ValueError(f"{item['file']}: unexpected tensor shape {x.shape}/{y.shape}")
        if sample_digest(x, y) != item.get("sha1"):
            raise ValueError(f"{item['file']}: hash mismatch against the split manifest")
        resolved.append((path, float(item["density"])))
    return resolved


def _summary(probs: np.ndarray, targets: np.ndarray) -> dict[str, float]:
    probs = np.asarray(probs, dtype=np.float32)
    targets = np.asarray(targets, dtype=np.float32)
    metrics = binary_metrics(probs, targets)
    metrics["dice_soft"] = dice_score(probs, targets)
    metrics["bce"] = binary_cross_entropy(probs, targets)
    copper = targets > 0.5
    empty = ~copper
    metrics["predicted_on_copper"] = float(probs[copper].mean()) if copper.any() else 0.0
    metrics["predicted_on_empty"] = float(probs[empty].mean()) if empty.any() else 0.0
    return metrics


def _sigmoid(logits: np.ndarray) -> np.ndarray:
    return 1.0 / (1.0 + np.exp(-logits))


def evaluate(
    onnx_path: Path,
    data_dir: Path,
    split_path: Path,
    json_out: Path | None = None,
    png_out: Path | None = None,
) -> dict:
    import onnxruntime as ort

    entries = indices_from_split_for_eval(Path(split_path), Path(data_dir))
    if not entries:
        raise ValueError(f"{split_path}: validation split is empty")

    session = ort.InferenceSession(
        str(onnx_path), providers=["CPUExecutionProvider"]
    )

    all_probs: list[np.ndarray] = []
    all_targets: list[np.ndarray] = []
    per_board: list[dict[str, float | str]] = []
    by_stratum: dict[str, list[tuple[np.ndarray, np.ndarray]]] = defaultdict(list)

    for path, density in entries:
        with np.load(path) as sample:
            x = sample["x"].astype(np.float32)
            y = sample["y"].astype(np.float32)
        (logits,) = session.run(None, {"board_grid": x[None]})
        probs = _sigmoid(logits)[0, 0]
        targets = y[0]
        board_dice = dice_score(probs, targets)
        per_board.append(
            {
                "file": path.name,
                "density": density,
                "stratum": stratum_name(density),
                "dice_soft": board_dice,
            }
        )
        all_probs.append(probs.ravel())
        all_targets.append(targets.ravel())
        by_stratum[stratum_name(density)].append((probs, targets))

    probs_all = np.concatenate(all_probs)
    targets_all = np.concatenate(all_targets)
    global_metrics = _summary(probs_all, targets_all)
    global_metrics["mean_board_dice"] = float(
        np.mean([float(board["dice_soft"]) for board in per_board])
    )

    strata: dict[str, dict[str, float]] = {}
    for name in STRATUM_LABELS:
        boards = by_stratum.get(name)
        if not boards:
            continue
        probs = np.concatenate([p.ravel() for p, _ in boards])
        targets = np.concatenate([t.ravel() for _, t in boards])
        metrics = _summary(probs, targets)
        metrics["boards"] = float(len(boards))
        metrics["mean_board_dice"] = float(
            np.mean([dice_score(p, t) for p, t in boards])
        )
        strata[name] = metrics

    report = {
        "model": str(onnx_path),
        "split": str(split_path),
        "boards": len(entries),
        "global": global_metrics,
        "strata": strata,
        "per_board": per_board,
    }

    if json_out is not None:
        Path(json_out).parent.mkdir(parents=True, exist_ok=True)
        Path(json_out).write_text(json.dumps(report, indent=2) + "\n")
    if png_out is not None:
        _plot(report, probs_all, targets_all, Path(png_out))
    return report


def _plot(
    report: dict, probs: np.ndarray, targets: np.ndarray, out: Path
) -> None:
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    out.parent.mkdir(parents=True, exist_ok=True)
    fig, axes = plt.subplots(1, 2, figsize=(12, 4))

    dense = probs[targets > 0.5]
    empty = probs[targets <= 0.5]
    axes[0].hist(
        [empty.ravel()[:200_000], dense.ravel()[:200_000]],
        bins=40,
        density=True,
        label=["empty cells", "copper cells"],
    )
    axes[0].set_title("Prediction calibration")
    axes[0].legend()

    boards = report["per_board"]
    axes[1].scatter(
        [float(b["density"]) for b in boards],
        [float(b["dice_soft"]) for b in boards],
        s=24,
    )
    axes[1].set_xlabel("board copper density")
    axes[1].set_ylabel("soft Dice")
    axes[1].set_title("Per-board Dice")
    fig.tight_layout()
    fig.savefig(out, dpi=110)
    plt.close(fig)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--onnx", type=Path, required=True)
    parser.add_argument("--data", type=Path, default=Path("data"))
    parser.add_argument("--split", type=Path, required=True)
    parser.add_argument("--json-out", type=Path, default=None)
    parser.add_argument("--png-out", type=Path, default=None)
    args = parser.parse_args(argv)

    report = evaluate(
        args.onnx,
        args.data,
        args.split,
        json_out=args.json_out,
        png_out=args.png_out,
    )
    print(
        json.dumps(
            {
                "model": report["model"],
                "boards": report["boards"],
                "global": report["global"],
                "strata": report["strata"],
            },
            indent=2,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
