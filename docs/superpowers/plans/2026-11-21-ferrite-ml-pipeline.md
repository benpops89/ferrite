# ferrite ML Pipeline Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Train the copper-density prior on `bshada/open-schematics` and run it inside `ferrite` via `tract-onnx`, biasing the placer and router.

**Architecture:** A standalone PyTorch CLI (`sinter/src/train_congestion.py`) trains a ~485k-param `CongestionUNet` on `.npz` tensors produced by `ferrite export-dataset`, and exports `congestion_v1.onnx`. `ferrite` embeds that ONNX via `include_bytes!` and implements the existing `DensityModel` trait with `tract-onnx`. The same Rust rasterizer powers both dataset export and live inference (zero skew).

**Tech Stack:** Rust (as in the core plan) + `tract-onnx`; Python 3.14 via `uv` (`torch`, `onnx`, `onnxruntime`, `numpy`, `matplotlib`).

**Spec:** `docs/superpowers/specs/2026-11-21-ferrite-design.md`

## Global Constraints

- Workspace is side-by-side: Rust crate at `ferrite/`, Python at `sinter/`; Python 3.14 is pinned in the workspace-root `mise.toml` and managed by `uv`. Rust crate paths in Files blocks are relative to `ferrite/`; `sinter/...` paths are relative to the repo root.
- `GRID_SIZE = 256` everywhere; input `(1, 3, 256, 256)`, target `(1, 1, 256, 256)`.
- ONNX export: opset 17, `dynamo=False`, static shape, input name `board_grid`, output name `congestion_logits`; `training=False` so BatchNorm is folded.
- Parity gate before the model ships: `max_abs_diff < 1e-4` vs `onnxruntime` on CPU.
- Architecture: encoder `24→48→96`, bottleneck `192` @ `16×16`, 3 `ConvTranspose2d` decoders with skip concat, `1×1` logit head (~485k params). Only tract-friendly ops (`Conv2d`, `BatchNorm2d`, `ReLU`, `MaxPool2d`, `ConvTranspose2d`).
- Training: `AdamW(lr=1e-3, weight_decay=1e-4)`, `BCEWithLogitsLoss + DiceLoss`, 90/10 split, 8× dihedral (`D4`) augmentation.
- `ml.rs` loads the model once at startup; inference in `--release` must complete in <15ms. The binary must build and run with `--no-ml` when the asset is absent.

## Review Focus

The five failure modes most likely to bite that no task's normal tests exercise:

1. ONNX exported with the wrong shape/name → `ml.rs` load fails with a message naming the expected shape/name. *(Task 3)*
2. Domain shift — a prior trained on dense professional boards misleads sparse hobbyist boards → keep `alpha` small, always allow `--no-ml`, and validate on a hobbyist-density sample. *(Task 4, 5)*
3. A tract-unsupported op sneaks into the export → the exact exported fixture is loaded by tract in the parity test. *(Task 2, 3)*
4. Input normalization mismatch between trainer and rasterizer → single shared rasterizer; parity test pins output equivalence. *(Task 2)*
5. Missing ONNX asset must not break the build → `include_bytes!` is feature/flag-gated; runtime degrades to the no-op model with a warning. *(Task 3)*

---

### Task 1: Python training workspace + board fetcher

**Files:**
- Create: `sinter/pyproject.toml` (uv project: `name = "sinter"`, `requires-python = ">=3.14"`; deps `torch`, `onnx`, `onnxruntime`, `numpy`, `matplotlib`, `pytest`)
- Create: `sinter/src/fetch_boards.py`
- Create: `sinter/tests/test_fetch_boards.py`

(No `sinter/mise.toml` — the workspace-root `mise.toml` pins `python = "3.14"` and `uv`; `uv run` uses the mise-provided Python.)

**Interfaces:**
- Produces: `python src/fetch_boards.py --out boards/ --max-boards 600` → writes one `.kicad_pcb` per row to `boards/`, using the `pcb_files` column of `bshada/open-schematics` (first `.kicad_pcb` entry per row).

- [ ] **Step 1: Write the failing test**

```python
def test_fetch_writes_kicad_pcb_files(tmp_path, monkeypatch):
    # monkeypatch the dataset loader to return 2 rows with pcb_files=[kicad_pcb_str]
    main(["--out", str(tmp_path), "--max-boards", "2"])
    assert sorted(p.name for p in tmp_path.glob("*.kicad_pcb")) == ["board_0.kicad_pcb", "board_1.kicad_pcb"]
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd sinter && uv run pytest tests/test_fetch_boards.py -q`
Expected: FAIL (module missing).

- [ ] **Step 3: Implement `fetch_boards.py`**

A small CLI (argparse) that loads the dataset (streaming parquet preferred, 6.7GB), takes the first `.kicad_pcb` string from `pcb_files`, writes it as `board_<i>.kicad_pcb`, and stops at `--max-boards`. No rasterization here — `ferrite export-dataset` does that.

- [ ] **Step 4: Run test to verify it passes**

Run: `cd sinter && uv run pytest tests/test_fetch_boards.py -q`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add sinter/
git commit -m "feat(ml): training workspace and open-schematics board fetcher"
```

### Task 2: CongestionUNet trainer + ONNX export

**Files:**
- Create: `sinter/src/train_congestion.py`
- Create: `sinter/src/model.py` (network + loss)
- Create: `sinter/tests/test_train.py`

**Interfaces:**
- Produces: `python src/train_congestion.py --data data/ --out checkpoints/congestion_v1.onnx --epochs N --batch-size B --lr 1e-3 --plot-out checkpoints/diagnostics.png`
  - Loads `*.npz` (`x` `(3,256,256)`, `y` `(1,256,256)`), 90/10 split, `D4` augmentation, trains, exports ONNX (opset 17, static, named `board_grid`/`congestion_logits`), writes a 2×3 `diagnostics.png` (worst boards, signed-error map, loss curve, calibration histogram), and asserts parity.

- [ ] **Step 1: Write the failing test**

```python
def test_train_one_epoch_and_export(tmp_path):
    # synthesize 4 .npz samples (3x256x256, 1x256x256)
    run_train(data=tmp_path, epochs=1, batch_size=2, out=tmp_path/"m.onnx")
    m = onnx.load(tmp_path/"m.onnx")
    assert m.graph.input[0].name == "board_grid"
    assert m.graph.output[0].name == "congestion_logits"
    # parity vs onnxruntime
    assert max_abs_diff(ort_run(m, x), torch_run(x)) < 1e-4
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd sinter && uv run pytest tests/test_train.py -q`
Expected: FAIL.

- [ ] **Step 3: Implement `model.py` + `train_congestion.py`**

`CongestionUNet` per the constraint; `BCEWithLogitsLoss + DiceLoss`; `D4` transform of `(x,y)` pairs; `torch.onnx.export(..., opset_version=17, do_constant_folding=True, input_names=["board_grid"], output_names=["congestion_logits"], dynamo=False)`. `--plot-out` renders the diagnostics with `matplotlib` (Agg). Verify parity against `onnxruntime` before writing the file.

- [ ] **Step 4: Run test to verify it passes**

Run: `cd sinter && uv run pytest tests/test_train.py -q`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add sinter/src sinter/tests/test_train.py
git commit -m "feat(ml): CongestionUNet trainer with ONNX export and diagnostics"
```

### Task 3: `ml.rs` tract-onnx inference

**Files:**
- Modify: `Cargo.toml` (add `tract-onnx`)
- Modify: `src/ml.rs`
- Create: `tests/fixtures/congestion_tiny.onnx` (tiny model exported by Task 2, committed) + `tests/fixtures/tiny_expected.bin`
- Test: `tests/ml_onnx.rs`

**Interfaces:**
- Consumes: `DensityModel` trait (core plan).
- Produces:
```rust
pub struct OnnxModel { plan: tract_onnx::prelude::SimplePlan }
impl OnnxModel {
    pub fn from_bytes(bytes: &[u8]) -> Result<Self>;          // builds + optimizes SimplePlan
    pub fn embedded() -> Option<Self>;                          // include_bytes!(asset) when feature enabled
}
impl DensityModel for OnnxModel { fn predict(&self, grid: &[f32]) -> Result<Vec<f32>>; }
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn matches_reference_within_1e4() {
    let model = OnnxModel::from_bytes(include_bytes!("fixtures/congestion_tiny.onnx")).unwrap();
    let heat = model.predict(&[0.0f32; 3*256*256]).unwrap();
    let expected: Vec<f32> = /* load tiny_expected.bin */;
    assert!(max_abs_diff(&heat, &expected) < 1e-4);
}
#[test]
fn embedded_is_none_without_asset() {
    // with the feature flag off, embedded() returns None (build doesn't break)
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --release ml_onnx`
Expected: FAIL (tract dep missing / impl missing).

- [ ] **Step 3: Implement `ml.rs`**

`from_bytes` parses the model and builds an optimized `SimplePlan` with input fact `f32::fact([1,3,256,256])`. `predict` reshapes the input, runs, applies `sigmoid` to raw logits if the model has no final activation (else uses probabilities directly), and returns the 65,536-element heatmap. `embedded()` is gated by a cargo feature (e.g. `ml-asset`) so the crate builds without the ONNX file.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --release ml_onnx`
Expected: PASS (and time the predict call: <15ms).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml src/ml.rs tests/fixtures/congestion_tiny.onnx tests/fixtures/tiny_expected.bin tests/ml_onnx.rs
git commit -m "feat(ml): tract-onnx DensityModel implementation"
```

### Task 4: ML hookup in placer/router

**Files:**
- Modify: `src/main.rs`
- Modify: `src/placer.rs` (accept `Option<&dyn DensityModel>` — already in the core plan, verify wiring)
- Modify: `src/router.rs`
- Test: `tests/ml_hookup.rs`

**Interfaces:**
- Produces: `main` loads `OnnxModel::embedded()` unless `--no-ml`, and passes it to `anneal`/`route`; placer cost uses `hotspot_score(heat, 0.7)` scaled by `w_ml`; router A* adds `alpha * heat[py*256+px]`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn model_changes_placement_cost() {
    // same board: anneal with NoopModel vs OnnxModel(fixture) -> reports differ in hotspot field
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --release ml_hookup`
Expected: FAIL.

- [ ] **Step 3: Implement the hookup**

Wire the model through `main` → `anneal`/`route`. Keep `alpha` and `w_ml` small (start `alpha=0.2`, `w_ml=1.0`), and ensure `--no-ml` always produces the same result as the no-op model.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --release ml_hookup`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/main.rs src/placer.rs src/router.rs tests/ml_hookup.rs
git commit -m "feat(ml): wire density prior into placer and router"
```

### Task 5: Pipeline validation smoke

**Files:**
- Modify: `sinter/README.md` (runbook for the rsync/ssh/scp flow from the spec)
- Test: `sinter/tests/test_pipeline_smoke.py`

- [ ] **Step 1: Write the failing test**

```python
def test_npz_to_onnx_to_rust_shape():
    # from a committed tiny .npz: load -> assert shapes -> export ONNX -> assert input/output names
    # (the Rust side of the parity check is Task 3's committed fixture)
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd sinter && uv run pytest tests/test_pipeline_smoke.py -q`
Expected: FAIL.

- [ ] **Step 3: Implement the smoke + runbook**

Add the smoke test and document the full training runbook (rsync `data/` + `src/` to the GPU box, `uv run train_congestion.py`, scp the ONNX + `diagnostics.png` back, copy ONNX to `ferrite/assets/`, re-enable the `ml-asset` feature).

- [ ] **Step 4: Run test to verify it passes**

Run: `cd sinter && uv run pytest tests/test_pipeline_smoke.py -q`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add sinter/
git commit -m "docs(ml): pipeline validation smoke and training runbook"
```
