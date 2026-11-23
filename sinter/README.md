# sinter

Trains `ferrite`'s copper-density prior and exports it as ONNX.

`sinter` fuses many example boards into one small model, the way sintering
fuses powder into a ferrite core.

## What it does

1. `src/fetch_boards.py` streams `bshada/open-schematics` and writes routed
   `.kicad_pcb` files to `boards/`. It reads only the text columns: the dataset's
   rendered-image columns are skipped, because decoding them is slow and one
   corrupt thumbnail aborts the whole stream.
2. `ferrite export-dataset` (the Rust side) rasterizes those boards into
   `data/*.npz` — `x` is `(3, 256, 256)`, `y` is `(1, 256, 256)`.
3. `src/train_congestion.py` trains `CongestionUNet` and exports
   `checkpoints/congestion_v1.onnx` with the fixed contract:
   input `board_grid (1,3,256,256)`, output `congestion_logits (1,1,256,256)`,
   opset 17, static shapes.

Zero train/serve skew: `ferrite` uses the same rasterizer that produced the
training tensors, so the model sees live boards exactly as it saw training ones.

## Local development

`mise` owns the virtualenv. `sinter/mise.toml` enables
`python.uv_venv_auto = "create|source"`, so walking into this directory creates
`.venv` with uv if it is missing, activates it, and puts `sinter/.venv/bin` first
on `PATH`. Walking back out deactivates it. There is nothing to source by hand.

```bash
cd sinter
mise run sync        # uv sync: install dependencies from uv.lock
python -m pytest -q   # runs against the activated venv
```

`mise run sync` is the only setup step. It applies the checked-in `uv.lock`, so
every machine gets the same torch build.

The test suite synthesizes its own `.npz` samples, so it needs no GPU and no
dataset download.

## Full run

```bash
# 1. Fetch boards (streams the dataset; ~600 boards)
cd sinter
mise run fetch                   # uv sync --extra fetch, then the fetcher

# 2. Rasterize with the exact code the router uses
cd ../ferrite
cargo run --release -- export-dataset --in-dir ../sinter/boards --out-dir ../sinter/data

# 3. Train and export
cd ../sinter
python src/train_congestion.py \
    --data data --out checkpoints/congestion_v1.onnx \
    --epochs 40 --batch-size 16 --lr 1e-3 \
    --plot-out checkpoints/diagnostics.png
```

## Remote GPU box

Only training needs the GPU. Sync data and code, train, copy the model back:

```bash
rsync -avz sinter/data/ sinter/src/ sinter/pyproject.toml \
      user@gpu-server:~/ferrite-sinter/

ssh user@gpu-server "cd ~/ferrite-sinter && uv sync \
  && python src/train_congestion.py --data data \
       --out checkpoints/congestion_v1.onnx --epochs 40 --batch-size 16 --lr 1e-3 \
       --plot-out checkpoints/diagnostics.png"

scp user@gpu-server:~/ferrite-sinter/checkpoints/congestion_v1.onnx \
    ferrite/assets/
scp user@gpu-server:~/ferrite-sinter/checkpoints/diagnostics.png ./
```

Run it in `tmux`; 40 epochs on a few thousand 256x256 samples is a coffee break,
not an overnight job.

### GPU driver notes

`.python-version` pins Python 3.14: `uv sync` otherwise picks 3.15, for which
`onnxruntime` has no wheel yet.

The lock resolves a CUDA 13 build of torch. On a driver that only supports
CUDA 12.x (for example 575.x / CUDA 12.9), replace it inside the remote venv:

```bash
uv pip install --python .venv/bin/python \
  --index-url https://download.pytorch.org/whl/cu128 torch==2.9.1
```

`.venv/bin/python -c 'import torch; print(torch.cuda.is_available())'` must
print `True` before starting a run.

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
