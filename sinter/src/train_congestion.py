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
import json
import random
from pathlib import Path

import numpy as np
import torch
from torch import nn

from model import CongestionUNet, combined_loss, count_parameters, dihedral_batch

GRID = 256
IN_CHANNELS = 3
INPUT_NAME = "board_grid"
OUTPUT_NAME = "congestion_logits"


def load_dataset(data_dir: Path) -> tuple[np.ndarray, np.ndarray]:
    """Read every `.npz` into NCHW arrays, rejecting anything off-contract."""
    files = sorted(Path(data_dir).glob("*.npz"))
    if not files:
        raise ValueError(f"no .npz samples in {data_dir}; run `ferrite export-dataset` first")

    xs: list[np.ndarray] = []
    ys: list[np.ndarray] = []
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
        xs.append(x)
        ys.append(y)
    return np.stack(xs), np.stack(ys)


def train(
    data: Path,
    epochs: int = 40,
    batch_size: int = 16,
    lr: float = 1e-3,
    out: Path | None = None,
    seed: int = 0,
    plot_out: Path | None = None,
    val_fraction: float = 0.10,
    device: str | None = None,
) -> dict[str, float]:
    torch.manual_seed(seed)
    np.random.seed(seed)
    random.seed(seed)

    x, y = load_dataset(Path(data))
    order = np.random.default_rng(seed).permutation(len(x))
    x, y = x[order], y[order]

    val_count = max(1, int(len(x) * val_fraction)) if len(x) > 1 else 0
    x_val, y_val = x[:val_count], y[:val_count]
    x_train, y_train = x[val_count:], y[val_count:]
    if len(x_train) == 0:
        x_train, y_train = x_val, y_val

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
        "samples": float(len(x)),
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
    parser.add_argument("--device", default=None)
    parser.add_argument("--plot-out", type=Path, default=Path("checkpoints/diagnostics.png"))
    args = parser.parse_args(argv)

    stats = train(
        data=args.data,
        epochs=args.epochs,
        batch_size=args.batch_size,
        lr=args.lr,
        out=args.out,
        seed=args.seed,
        plot_out=args.plot_out,
        device=args.device,
    )
    print(json.dumps(stats, indent=2))
    print(f"wrote {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
