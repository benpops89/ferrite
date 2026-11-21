# sinter

Trains `ferrite`'s copper-density prior and exports it as ONNX.

`sinter` fuses many example boards into one small model, the way sintering
fuses powder into a ferrite core.

## What it does

1. `src/fetch_boards.py` streams `bshada/open-schematics` and writes routed
   `.kicad_pcb` files to `boards/`.
2. `ferrite export-dataset` (the Rust side) rasterizes those boards into
   `data/*.npz` — `x` is `(3, 256, 256)`, `y` is `(1, 256, 256)`.
3. `src/train_congestion.py` trains `CongestionUNet` and exports
   `checkpoints/congestion_v1.onnx` with the fixed contract:
   input `board_grid (1,3,256,256)`, output `congestion_logits (1,1,256,256)`,
   opset 17, static shapes.

Zero train/serve skew: `ferrite` uses the same rasterizer that produced the
training tensors, so the model sees live boards exactly as it saw training ones.

## Local development

```bash
cd sinter
uv venv --python 3.14 .venv
uv pip install --python .venv/bin/python -e . --group dev
.venv/bin/python -m pytest -q
```

The test suite synthesizes its own `.npz` samples, so it needs no GPU and no
dataset download.

## Full run

```bash
# 1. Fetch boards (streams the dataset; ~600 boards)
cd sinter
uv pip install --python .venv/bin/python datasets
.venv/bin/python src/fetch_boards.py --out boards --max-boards 600

# 2. Rasterize with the exact code the router uses
cd ../ferrite
cargo run --release -- export-dataset --in-dir ../sinter/boards --out-dir ../sinter/data

# 3. Train and export
cd ../sinter
.venv/bin/python src/train_congestion.py \
    --data data --out checkpoints/congestion_v1.onnx \
    --epochs 40 --batch-size 16 --lr 1e-3 \
    --plot-out checkpoints/diagnostics.png
```

## Remote GPU box

Only training needs the GPU. Sync data and code, train, copy the model back:

```bash
rsync -avz sinter/data/ sinter/src/ sinter/pyproject.toml \
      user@gpu-server:~/ferrite-sinter/

ssh user@gpu-server "cd ~/ferrite-sinter && uv venv --python 3.14 .venv \
  && uv pip install --python .venv/bin/python -e . \
  && .venv/bin/python src/train_congestion.py --data data \
       --out checkpoints/congestion_v1.onnx --epochs 40 --batch-size 16 --lr 1e-3 \
       --plot-out checkpoints/diagnostics.png"

scp user@gpu-server:~/ferrite-sinter/checkpoints/congestion_v1.onnx \
    ferrite/assets/
scp user@gpu-server:~/ferrite-sinter/checkpoints/diagnostics.png ./
```

Run it in `tmux`; 40 epochs on a few thousand 256x256 samples is a coffee break,
not an overnight job.

## Wiring the model into ferrite

```bash
cp sinter/checkpoints/congestion_v1.onnx ferrite/assets/
cd ferrite
cargo build --release --features ml-asset
cargo test --release ml_onnx      # parity gate: max abs diff < 1e-4
```

Then `ferrite place` and `ferrite route` use the prior automatically, and
`--no-ml` turns it off.

## Reading `diagnostics.png`

Six panels: the worst validation board's input pads, its ground-truth copper,
the model's prediction, the mean signed error map (`RdBu_r`, red = over-
predicted), the loss curves, and a calibration histogram. If the histogram's
"empty cells" and "dense copper" curves overlap, the model is not separating
copper from empty space and wants more data or more epochs.
