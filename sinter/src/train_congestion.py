"""Train the copper-density prior and export it as ONNX for `ferrite`.

Run over SSH on the GPU box:

    uv run src/train_congestion.py --data ./data --out ./checkpoints/congestion_v1.onnx \\
        --epochs 40 --batch-size 16 --lr 1e-3 --plot-out ./checkpoints/diagnostics.png

The export contract is fixed: input `board_grid` (1,3,256,256), output
`congestion_logits` (1,1,256,256), opset 17, static shapes.
"""

from __future__ import annotations

import argparse
import copy
import hashlib
import json
import math
import random
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import torch
from torch import nn

from model import CongestionUNet, combined_loss, count_parameters, dihedral_batch

GRID = 256
IN_CHANNELS = 3
INPUT_NAME = "board_grid"
OUTPUT_NAME = "congestion_logits"

DENSITY_BINS: tuple[tuple[float, float], ...] = (
    (0.0, 0.01),
    (0.01, 0.02),
    (0.02, 0.05),
    (0.05, 0.10),
    (0.10, math.inf),
)
STRATUM_LABELS = ("<1%", "1-2%", "2-5%", "5-10%", ">=10%")


def sample_digest(x: np.ndarray, y: np.ndarray) -> str:
    """Stable content hash used for deduplication and split manifests."""
    return hashlib.sha1(x.tobytes() + y.tobytes()).hexdigest()


def stratum_of(density: float) -> int:
    for index, (low, high) in enumerate(DENSITY_BINS):
        if low <= density < high:
            return index
    return len(DENSITY_BINS) - 1


@dataclass(frozen=True)
class Sample:
    path: Path
    x: np.ndarray
    y: np.ndarray

    @property
    def density(self) -> float:
        return float(self.y.mean())

    @property
    def digest(self) -> str:
        return sample_digest(self.x, self.y)

    @property
    def stratum(self) -> int:
        return stratum_of(self.density)


def load_samples(data_dir: Path) -> list[Sample]:
    """Read every `.npz` into validated samples, keeping one per content hash."""
    files = sorted(Path(data_dir).glob("*.npz"))
    if not files:
        raise ValueError(f"no .npz samples in {data_dir}; run `ferrite export-dataset` first")

    samples: list[Sample] = []
    seen: set[str] = set()
    for path in files:
        with np.load(path) as sample:
            x = sample["x"].astype(np.float32)
            y = sample["y"].astype(np.float32)
        if x.shape != (IN_CHANNELS, GRID, GRID):
            raise ValueError(
                f"{path.name}: x has shape {x.shape}, expected {(IN_CHANNELS, GRID, GRID)} "
                f"(grid size must be {GRID})"
            )
        if y.shape != (1, GRID, GRID):
            raise ValueError(
                f"{path.name}: y has shape {y.shape}, expected {(1, GRID, GRID)} "
                f"(grid size must be {GRID})"
            )
        candidate = Sample(path=path, x=x, y=y)
        if candidate.digest in seen:
            continue
        seen.add(candidate.digest)
        samples.append(candidate)
    return samples


def load_dataset(data_dir: Path) -> tuple[np.ndarray, np.ndarray]:
    """Read every unique `.npz` into NCHW arrays, rejecting anything off-contract."""
    samples = load_samples(Path(data_dir))
    return np.stack([s.x for s in samples]), np.stack([s.y for s in samples])


def stratified_split(
    samples: list[Sample], val_fraction: float = 0.20, seed: int = 0
) -> tuple[list[int], list[int]]:
    """Split deterministically so every density stratum reaches validation."""
    groups: dict[int, list[int]] = {}
    for index, sample in enumerate(samples):
        groups.setdefault(sample.stratum, []).append(index)

    rng = np.random.default_rng(seed)
    train: list[int] = []
    val: list[int] = []
    for stratum in sorted(groups):
        group = [int(i) for i in rng.permutation(groups[stratum])]
        n = len(group)
        if n == 1:
            n_val = 1
        else:
            n_val = max(1, round(val_fraction * n))
            n_val = min(n_val, n - 1)
        val.extend(group[:n_val])
        train.extend(group[n_val:])

    if not train:
        raise ValueError("not enough samples to leave any for training")
    return train, val


def write_split(
    path: Path,
    samples: list[Sample],
    train_idx: list[int],
    val_idx: list[int],
    seed: int,
    val_fraction: float,
) -> dict:
    def entry(index: int) -> dict[str, object]:
        sample = samples[index]
        return {
            "file": sample.path.name,
            "density": sample.density,
            "sha1": sample.digest,
        }

    payload = {
        "version": 1,
        "seed": seed,
        "val_fraction": val_fraction,
        "bins": [[low, None if math.isinf(high) else high] for low, high in DENSITY_BINS],
        "train": [entry(i) for i in train_idx],
        "val": [entry(i) for i in val_idx],
    }
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload, indent=2) + "\n")
    return payload


def read_split(path: Path) -> dict:
    payload = json.loads(Path(path).read_text())
    if payload.get("version") != 1:
        raise ValueError(f"{path}: unsupported split version {payload.get('version')!r}")
    return payload


def indices_from_split(split: dict, samples: list[Sample]) -> tuple[list[int], list[int]]:
    by_digest = {sample.digest: index for index, sample in enumerate(samples)}

    def resolve(entries: list[dict]) -> list[int]:
        resolved: list[int] = []
        for item in entries:
            digest = item.get("sha1")
            if digest not in by_digest:
                raise ValueError(
                    f"split references {item.get('file')!r} whose hash is missing from the dataset"
                )
            resolved.append(by_digest[digest])
        return resolved

    train = resolve(split.get("train", []))
    val = resolve(split.get("val", []))
    if {samples[i].digest for i in train} & {samples[i].digest for i in val}:
        raise ValueError("split has the same board in train and validation")
    return train, val


def count_by_stratum(samples: list[Sample], indices: list[int]) -> dict[str, int]:
    counts = {label: 0 for label in STRATUM_LABELS}
    for index in indices:
        counts[STRATUM_LABELS[samples[index].stratum]] += 1
    return counts


def train(
    data: Path,
    epochs: int = 40,
    batch_size: int = 16,
    lr: float = 1e-3,
    out: Path | None = None,
    seed: int = 0,
    plot_out: Path | None = None,
    val_fraction: float = 0.20,
    device: str | None = None,
    split_in: Path | None = None,
    split_out: Path | None = None,
) -> dict[str, object]:
    torch.manual_seed(seed)
    np.random.seed(seed)
    random.seed(seed)

    samples = load_samples(Path(data))
    if split_in is not None:
        train_idx, val_idx = indices_from_split(read_split(Path(split_in)), samples)
    else:
        train_idx, val_idx = stratified_split(samples, val_fraction=val_fraction, seed=seed)
        if split_out is None and out is not None:
            split_out = Path(out).with_suffix(".split.json")
        if split_out is not None:
            write_split(Path(split_out), samples, train_idx, val_idx, seed, val_fraction)

    x = np.stack([s.x for s in samples])
    y = np.stack([s.y for s in samples])
    x_train, y_train = x[train_idx], y[train_idx]
    x_val, y_val = x[val_idx], y[val_idx]

    resolved = device or ("cuda" if torch.cuda.is_available() else "cpu")
    model = CongestionUNet().to(resolved)
    optimiser = torch.optim.AdamW(model.parameters(), lr=lr, weight_decay=1e-4)

    history: list[dict[str, float]] = []
    generator = torch.Generator().manual_seed(seed)

    for epoch in range(epochs):
        model.train()
        permutation = torch.randperm(len(x_train), generator=generator)
        train_total, batches = 0.0, 0
        for start in range(0, len(x_train), batch_size):
            picks = permutation[start : start + batch_size]
            xb = torch.from_numpy(x_train[picks.numpy()]).to(resolved)
            yb = torch.from_numpy(y_train[picks.numpy()]).to(resolved)
            xb, yb = dihedral_batch(xb, yb, generator)

            optimiser.zero_grad()
            loss = combined_loss(model(xb), yb)
            loss.backward()
            optimiser.step()
            train_total += float(loss.detach())
            batches += 1

        val_loss = float("nan")
        if len(x_val):
            model.eval()
            with torch.no_grad():
                val_loss = float(
                    combined_loss(
                        model(torch.from_numpy(x_val).to(resolved)),
                        torch.from_numpy(y_val).to(resolved),
                    )
                )
        history.append(
            {"epoch": epoch + 1, "train": train_total / max(batches, 1), "val": val_loss}
        )

    if out is not None:
        export_onnx(model, Path(out), x_val if len(x_val) else x_train)
    if plot_out is not None:
        plot_diagnostics(history, model, x_val, y_val, Path(plot_out), resolved)

    return {
        "epochs": float(epochs),
        "parameters": float(count_parameters(model)),
        "train_loss": history[-1]["train"] if history else float("nan"),
        "val_loss": history[-1]["val"] if history else float("nan"),
        "samples": float(len(samples)),
        "train_boards": float(len(train_idx)),
        "val_boards": float(len(val_idx)),
        "val_by_stratum": count_by_stratum(samples, val_idx),
        "device": resolved,
    }


def export_onnx(model: nn.Module, out: Path, reference_input: np.ndarray) -> Path:
    """Export with the exact contract `ferrite`'s tract-onnx loader expects."""
    out.parent.mkdir(parents=True, exist_ok=True)
    # Export from a CPU copy: training may be on CUDA, and torch.onnx.export
    # does not move the example input to the model's device. Deep-copying also
    # leaves the live model usable for diagnostics on its original device.
    export_model = copy.deepcopy(model).cpu().eval()
    example = torch.from_numpy(reference_input[:1]).float()

    torch.onnx.export(
        export_model,
        (example,),
        str(out),
        input_names=[INPUT_NAME],
        output_names=[OUTPUT_NAME],
        opset_version=17,
        do_constant_folding=True,
        dynamo=False,
        export_params=True,
    )

    import onnx

    proto = onnx.load(str(out))
    onnx.checker.check_model(proto)
    dims = [d.dim_value for d in proto.graph.input[0].type.tensor_type.shape.dim]
    if dims != [1, IN_CHANNELS, GRID, GRID]:
        raise ValueError(f"exported input has shape {dims}, expected [1,3,{GRID},{GRID}]")
    return out


def verify_parity(onnx_path: Path, pytorch_output: np.ndarray, sample: np.ndarray) -> float:
    """Max absolute difference against onnxruntime on CPU."""
    import onnxruntime as ort

    session = ort.InferenceSession(str(onnx_path), providers=["CPUExecutionProvider"])
    (onnx_out,) = session.run(None, {INPUT_NAME: sample})
    return float(np.max(np.abs(onnx_out - pytorch_output)))


def plot_diagnostics(
    history: list[dict[str, float]],
    model: nn.Module,
    x_val: np.ndarray,
    y_val: np.ndarray,
    out: Path,
    device: str,
) -> None:
    """2x3 figure: worst boards, signed error, loss curves, calibration."""
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    out.parent.mkdir(parents=True, exist_ok=True)
    fig, axes = plt.subplots(2, 3, figsize=(16, 9))

    if len(x_val):
        model.eval()
        with torch.no_grad():
            logits = model(torch.from_numpy(x_val).to(device))
            probs = torch.sigmoid(logits).cpu().numpy()[:, 0]
        targets = y_val[:, 0]
        # Dice per board: lowest scores are the worst predictions.
        inter = (probs * targets).sum(axis=(1, 2))
        denom = probs.sum(axis=(1, 2)) + targets.sum(axis=(1, 2))
        dice = (2 * inter + 1) / (denom + 1)
        worst = np.argsort(dice)[:1]
        idx = int(worst[0])
        axes[0, 0].imshow(x_val[idx, 0], cmap="magma")
        axes[0, 0].set_title(f"Input pads (worst board, dice={dice[idx]:.3f})")
        axes[0, 1].imshow(targets[idx], cmap="magma")
        axes[0, 1].set_title("Ground-truth copper")
        axes[0, 2].imshow(probs[idx], cmap="magma")
        axes[0, 2].set_title("Predicted density")

        signed = (probs.mean(axis=0) - targets.mean(axis=0))
        image = axes[1, 0].imshow(signed, cmap="RdBu_r", vmin=-1, vmax=1)
        axes[1, 0].set_title("Signed error (pred - target, mean)")
        fig.colorbar(image, ax=axes[1, 0])

        dense = probs[targets > 0.5]
        empty = probs[targets <= 0.5]
        axes[1, 2].hist(
            [empty.ravel()[:200_000], dense.ravel()[:200_000]],
            bins=40,
            density=True,
            label=["empty cells", "dense copper"],
        )
        axes[1, 2].set_title("Prediction calibration")
        axes[1, 2].legend()

    epochs = [h["epoch"] for h in history]
    axes[1, 1].plot(epochs, [h["train"] for h in history], label="train")
    axes[1, 1].plot(epochs, [h["val"] for h in history], label="val")
    axes[1, 1].set_title("Loss")
    axes[1, 1].legend()

    for ax in axes.ravel():
        ax.set_xticks([])
        ax.set_yticks([])
    fig.tight_layout()
    fig.savefig(out, dpi=110)
    plt.close(fig)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, default=Path("data"))
    parser.add_argument("--out", type=Path, default=Path("checkpoints/congestion_v1.onnx"))
    parser.add_argument("--epochs", type=int, default=40)
    parser.add_argument("--batch-size", type=int, default=16)
    parser.add_argument("--lr", type=float, default=1e-3)
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--val-fraction", type=float, default=0.20)
    parser.add_argument("--device", default=None)
    parser.add_argument("--plot-out", type=Path, default=Path("checkpoints/diagnostics.png"))
    parser.add_argument("--split-in", type=Path, default=None)
    parser.add_argument("--split-out", type=Path, default=None)
    parser.add_argument(
        "--split-only",
        action="store_true",
        help="write/print the train/val split without training",
    )
    args = parser.parse_args(argv)

    if args.split_only:
        samples = load_samples(args.data)
        if args.split_in is not None:
            train_idx, val_idx = indices_from_split(read_split(args.split_in), samples)
        else:
            train_idx, val_idx = stratified_split(samples, args.val_fraction, args.seed)
            if args.split_out is not None:
                write_split(args.split_out, samples, train_idx, val_idx, args.seed, args.val_fraction)
        print(
            json.dumps(
                {
                    "samples": len(samples),
                    "train": len(train_idx),
                    "val": len(val_idx),
                    "val_by_stratum": count_by_stratum(samples, val_idx),
                },
                indent=2,
            )
        )
        return 0

    stats = train(
        data=args.data,
        epochs=args.epochs,
        batch_size=args.batch_size,
        lr=args.lr,
        out=args.out,
        seed=args.seed,
        plot_out=args.plot_out,
        val_fraction=args.val_fraction,
        device=args.device,
        split_in=args.split_in,
        split_out=args.split_out,
    )
    print(json.dumps(stats, indent=2))
    print(f"wrote {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
