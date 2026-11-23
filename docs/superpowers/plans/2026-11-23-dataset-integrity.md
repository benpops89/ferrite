# Dataset Integrity and v1 Re-evaluation Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Repair the training-data path (KiCad 5 modules, empty-input samples, duplicates, unstratified split), then re-score v1 and retrain the unchanged v1 recipe on repaired data.

**Architecture:** Keep one rasterizer and the existing ONNX contract. Add format support in the Rust parser, cheap rejection/deduplication in the exporter, a deterministic density-stratified split with a saved manifest in `sinter`, and a standalone evaluator shared by the old and retrained checkpoints.

**Tech Stack:** Rust (crate `ferrite`), Python 3.14 + PyTorch + onnxruntime + numpy (`sinter`), `cargo test`, `pytest`.

**Spec:** `docs/superpowers/specs/2026-11-23-dataset-integrity-design.md`

## Global Constraints

- ONNX contract is fixed: `board_grid (1,3,256,256)` -> `congestion_logits (1,1,256,256)`, opset 17, static batch 1.
- One rasterizer for export and live inference; no train/serve skew.
- Do not change model architecture, loss, optimizer, epochs, batch size, or augmentation.
- Do not overwrite `sinter/data/` or `sinter/checkpoints/congestion_v1.onnx`; use `data_repaired/` and `congestion_v1_repaired.onnx`.
- Keep the prior opt-in; do not enable `ml-asset` by default.
- Rust crate should not gain a new hashing dependency.
- Training target is `coruscant` (`ben@10.0.1.200`); local machine has no GPU.
- All new production code is written test-first: run the test, watch it fail, then implement.

## Review Focus

- KiCad 5 pads use `(net 1 GND)` as often as `(net 1 "GND")`; parsing must not drop pads or nets because of quoting.
- A board file that contains both `(module ...)` and `(footprint ...)` forms must count each footprint exactly once.
- A density stratum with one sample must not leave training empty or validation short.
- The evaluator must refuse a missing file or a hash mismatch instead of silently scoring a different board set.
- The evaluator must use batch 1 even when a board set is large; the exported graph has a static batch dimension.

---

### Task 1: Parse KiCad 5 `(module ...)` footprints

**Files:**
- Modify: `ferrite/src/pcb/model.rs` (`parse_board`)
- Create: `ferrite/tests/fixtures/v5-module.kicad_pcb`
- Test: `ferrite/tests/model.rs`

**Interfaces:**
- Consumes: `pcb::sexp::parse`, `parse_board(forms: &[Node]) -> Result<Board>`
- Produces: `Board.footprints` populated from both `footprint` and `module` nodes; no signature change.

- [ ] **Step 1: Write the failing tests**

Add to `ferrite/tests/model.rs`:

```rust
#[test]
fn kicad5_module_footprints_are_parsed() {
    let text = include_str!("fixtures/v5-module.kicad_pcb");
    let board = parse_board(&sexp::parse(text).unwrap()).unwrap();

    assert_eq!(board.footprints.len(), 1);
    let fp = &board.footprints[0];
    assert_eq!(fp.reference, "U1");
    assert_eq!(fp.at, (50.0, 40.0));
    assert_eq!(fp.pads.len(), 2);
    assert_eq!(fp.pads[0].number, "1");
    assert_eq!(fp.pads[0].net_id, 2);
    assert_eq!(fp.pads[0].size, (1.0, 0.9));
}

#[test]
fn module_and_footprint_nodes_are_each_counted_once() {
    let text = r#"(kicad_pcb (version 20240108) (generator "pcbnew")
      (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
      (net 0 "")
      (module "Old:FP" (layer "F.Cu") (at 10 10)
        (fp_text reference "U1" (at 0 0) (layer "F.SilkS"))
        (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 0)))
      (footprint "New:FP" (layer "F.Cu") (at 20 20)
        (fp_text reference "U2" (at 0 0) (layer "F.SilkS"))
        (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 0)))
      (gr_rect (start 0 0) (end 40 40) (layer "Edge.Cuts")))"#;
    let board = parse_board(&sexp::parse(text).unwrap()).unwrap();

    assert_eq!(board.footprints.len(), 2);
    let refs: Vec<&str> = board.footprints.iter().map(|f| f.reference.as_str()).collect();
    assert_eq!(refs, vec!["U1", "U2"]);
}
```

Create `ferrite/tests/fixtures/v5-module.kicad_pcb` with a KiCad 5 header and one module:

```lisp
(kicad_pcb (version 20171130) (host pcbnew "(5.1.10)-1")
  (general (thickness 1.6))
  (paper "A4")
  (layers
    (0 "F.Cu" signal)
    (31 "B.Cu" signal)
    (44 "Edge.Cuts" user)
  )
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
  (net 1 "GND")
  (net 2 "VCC")
  (module "Package_SO:SOIC-8_3.9x4.9mm_P1.27mm" (layer "F.Cu") (tedit 5A02FF57) (tstamp 0)
    (at 50 40 0)
    (fp_text reference "U1" (at 0 -3) (layer "F.SilkS") (effects (font (size 1 1) (thickness 0.15))))
    (fp_text value "LM358" (at 0 3) (layer "F.Fab") (effects (font (size 1 1) (thickness 0.15))))
    (pad "1" smd rect (at -0.8 0) (size 1 0.9) (layers "F.Cu" "F.Paste" "F.Mask") (net 2 VCC))
    (pad "2" smd rect (at 0.8 0) (size 1 0.9) (layers "F.Cu" "F.Paste" "F.Mask") (net 1 GND))
  )
  (gr_rect (start 10 10) (end 60 50) (layer "Edge.Cuts"))
  (segment (start 50.8 40) (end 55 45) (width 0.25) (layer "F.Cu") (net 1))
)
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --test model`

Expected: FAIL, `board.footprints.len()` is `0` for the first test.

- [ ] **Step 3: Implement the parser change**

In `parse_board`, replace the single `find_all("footprint")` loop with one iteration over the root's direct children that accepts either head. Keep file order so placement output is stable:

```rust
if let Node::List(items) = root {
    for node in items {
        if matches!(node.head(), Some("footprint") | Some("module")) {
            board.footprints.push(parse_footprint(node)?);
        }
    }
}
```

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cd ferrite && cargo test --test model`

Expected: all model tests PASS, including the new two.

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/pcb/model.rs ferrite/tests/model.rs ferrite/tests/fixtures/v5-module.kicad_pcb
git commit -m "fix(pcb): parse KiCad 5 module footprints"
```

---

### Task 2: Reject empty-input and duplicate-source samples at export

**Files:**
- Modify: `ferrite/src/dataset.rs`
- Test: `ferrite/tests/dataset.rs`

**Interfaces:**
- Consumes: `export_dataset(in_dir: &Path, out_dir: &Path, layers: LayerFilter) -> Result<DatasetReport>`
- Produces: new skip reasons `duplicate-source` and `no-pad-signal`; `DatasetReport.boards` counts only samples with a nonzero pad channel. No signature change.

- [ ] **Step 1: Write the failing tests**

Add to `ferrite/tests/dataset.rs`:

```rust
fn write_board(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
}

#[test]
fn identical_source_boards_export_once() {
    let dir = tmp("dupe-in");
    let out = tmp("dupe-out");
    let text = std::fs::read_to_string("tests/fixtures/boards/routed.kicad_pcb").unwrap();
    write_board(&dir.join("a.kicad_pcb"), &text);
    write_board(&dir.join("b.kicad_pcb"), &text);

    let report = export_dataset(&dir, &out, LayerFilter::Any).unwrap();

    assert_eq!(report.boards, 1, "{report:?}");
    assert_eq!(report.skipped.get("duplicate-source").copied(), Some(1));
    assert!(out.join("a.npz").exists());
    assert!(!out.join("b.npz").exists());
}

#[test]
fn board_without_a_pad_signal_is_skipped() {
    let dir = tmp("nopad-in");
    let out = tmp("nopad-out");
    let text = std::fs::read_to_string("tests/fixtures/boards/routed.kicad_pcb")
        .unwrap()
        .replace("(at 50 40 90)", "(at -100 -100 0)");
    write_board(&dir.join("offboard.kicad_pcb"), &text);

    let report = export_dataset(&dir, &out, LayerFilter::Any).unwrap();

    assert_eq!(report.boards, 0, "{report:?}");
    assert_eq!(report.skipped.get("no-pad-signal").copied(), Some(1));
    assert!(!out.join("offboard.npz").exists());
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --test dataset`

Expected: FAIL, both boards exported and no skip counters.

- [ ] **Step 3: Implement source hashing, deduplication, and pad-signal rejection**

In `ferrite/src/dataset.rs`:

1. Import `std::collections::hash_map::DefaultHasher`, `std::collections::HashMap`, `std::hash::{Hash, Hasher}`, and `ndarray::Axis`.
2. In `export_dataset`, create `let mut seen_sources: HashMap<u64, PathBuf> = HashMap::new();` and pass `&mut seen_sources` to `export_one`.
3. In `export_one`, read bytes with `std::fs::read`, hash them with a small helper:
   ```rust
   fn source_hash(bytes: &[u8]) -> u64 {
       let mut hasher = DefaultHasher::new();
       bytes.hash(&mut hasher);
       hasher.finish()
   }
   ```
   If the hash is already present, return `Ok(Outcome::Skipped("duplicate-source"))`; otherwise insert the path. Convert bytes to `String` with `String::from_utf8(...)` and map failure to `("unreadable", ...)`.
4. After `let x = board_to_input(...)`, reject samples whose pad channel is all zero:
   ```rust
   if !x.index_axis(Axis(0), 0).iter().any(|v| *v > 0.0) {
       return Ok(Outcome::Skipped("no-pad-signal"));
   }
   ```
   Place this before generating the target or writing the `.npz`.

- [ ] **Step 4: Run the dataset tests, then the Rust suite**

Run: `cd ferrite && cargo test --test dataset`
Expected: all dataset tests PASS.

Run: `cd ferrite && cargo test --release`
Expected: full suite PASS (was 144 tests; count increases).

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/dataset.rs ferrite/tests/dataset.rs
git commit -m "fix(dataset): skip duplicate sources and empty pad inputs"
```

---

### Task 3: Deduplicate samples, stratify the split, and save the manifest

**Files:**
- Modify: `sinter/src/train_congestion.py`
- Create: `sinter/tests/test_split.py`
- Test: existing `sinter/tests/test_train.py` must keep passing.

**Interfaces:**
- Produces:
  - `@dataclass(frozen=True) class Sample`: fields `path: Path`, `x: np.ndarray`, `y: np.ndarray`; properties `density: float`, `digest: str`.
  - `DENSITY_BINS: tuple[tuple[float, float], ...]`
  - `sample_digest(x: np.ndarray, y: np.ndarray) -> str`
  - `load_samples(data_dir: Path) -> list[Sample]`
  - `load_dataset(data_dir: Path) -> tuple[np.ndarray, np.ndarray]` (unchanged public behavior)
  - `stratum_of(density: float) -> int`
  - `stratified_split(samples: list[Sample], val_fraction: float, seed: int) -> tuple[list[int], list[int]]`
  - `write_split(path: Path, samples: list[Sample], train_idx: list[int], val_idx: list[int], seed: int, val_fraction: float) -> dict`
  - `read_split(path: Path) -> dict`
  - `indices_from_split(split: dict, samples: list[Sample]) -> tuple[list[int], list[int]]`
  - `train(..., split_in: Path | None = None, split_out: Path | None = None)`; when `split_out` is `None` and `out` is set, default to `out.with_suffix(".split.json")`.
  - CLI flags `--split-only`, `--split-in`, `--split-out`; `--val-fraction` default `0.20`.
- Split JSON shape:
  ```json
  {
    "version": 1,
    "seed": 0,
    "val_fraction": 0.2,
    "bins": [[0.0, 0.01], [0.01, 0.02], [0.02, 0.05], [0.05, 0.1], [0.1, null]],
    "train": [{"file": "board_001.npz", "density": 0.031, "sha1": "..."}],
    "val": [{"file": "board_002.npz", "density": 0.006, "sha1": "..."}]
  }
  ```

- [ ] **Step 1: Write the failing tests**

Create `sinter/tests/test_split.py`:

```python
import json
from pathlib import Path

import numpy as np
import pytest

from train_congestion import (
    GRID,
    Sample,
    indices_from_split,
    load_samples,
    read_split,
    stratified_split,
    write_split,
)


def make_sample(path: Path, density: float, seed: int = 0) -> None:
    rng = np.random.default_rng(seed)
    x = rng.random((3, GRID, GRID), dtype=np.float32)
    y = np.zeros((1, GRID, GRID), dtype=np.float32)
    side = max(1, int(round((density * GRID * GRID) ** 0.5)))
    y[:, :side, :side] = 1.0
    np.savez(path, x=x, y=y)


def samples(tmp_path: Path, densities: list[float]) -> list[Sample]:
    data = tmp_path / "data"
    data.mkdir()
    for i, density in enumerate(densities):
        make_sample(data / f"board_{i:03d}.npz", density, seed=i)
    return load_samples(data)


def test_duplicate_tensors_collapse_to_one_sample(tmp_path):
    data = tmp_path / "data"
    data.mkdir()
    make_sample(data / "a.npz", 0.03, seed=1)
    make_sample(data / "b.npz", 0.03, seed=1)

    loaded = load_samples(data)

    assert len(loaded) == 1
    assert loaded[0].path.name == "a.npz"


def test_every_density_stratum_gets_validation_samples(tmp_path):
    loaded = samples(tmp_path, [0.005, 0.005, 0.015, 0.015, 0.03, 0.03, 0.03, 0.07, 0.07, 0.15])

    train_idx, val_idx = stratified_split(loaded, val_fraction=0.2, seed=0)

    val_strata = {loaded[i].stratum for i in val_idx}
    assert val_strata == {0, 1, 2, 3, 4}
    assert train_idx
    assert set(train_idx).isdisjoint(val_idx)


def test_split_is_deterministic_and_disjoint(tmp_path):
    loaded = samples(tmp_path, [0.005] * 5 + [0.03] * 10 + [0.15] * 5)

    a = stratified_split(loaded, val_fraction=0.2, seed=7)
    b = stratified_split(loaded, val_fraction=0.2, seed=7)
    c = stratified_split(loaded, val_fraction=0.2, seed=8)

    assert a == b
    assert a != c
    assert {loaded[i].digest for i in a[0]}.isdisjoint(loaded[i].digest for i in a[1])


def test_split_manifest_round_trips(tmp_path):
    loaded = samples(tmp_path, [0.005, 0.015, 0.03, 0.07, 0.15, 0.03])
    train_idx, val_idx = stratified_split(loaded, val_fraction=0.2, seed=3)
    path = tmp_path / "split.json"

    write_split(path, loaded, train_idx, val_idx, seed=3, val_fraction=0.2)
    split = read_split(path)
    back_train, back_val = indices_from_split(split, loaded)

    assert [loaded[i].path.name for i in back_train] == [loaded[i].path.name for i in train_idx]
    assert [loaded[i].path.name for i in back_val] == [loaded[i].path.name for i in val_idx]


def test_split_manifest_rejects_a_tampered_hash(tmp_path):
    loaded = samples(tmp_path, [0.03, 0.07])
    train_idx, val_idx = stratified_split(loaded, val_fraction=0.2, seed=0)
    path = tmp_path / "split.json"
    write_split(path, loaded, train_idx, val_idx, seed=0, val_fraction=0.2)

    split = read_split(path)
    split["val"][0]["sha1"] = "not-the-real-hash"

    with pytest.raises(ValueError, match="hash"):
        indices_from_split(split, loaded)
```

Add to `sinter/tests/test_train.py`:

```python
def test_training_writes_a_split_manifest(tmp_path):
    data = make_samples(tmp_path, n=10)
    out = tmp_path / "m.onnx"
    split_out = tmp_path / "m.split.json"

    train(data=data, epochs=1, batch_size=2, out=out, seed=0, plot_out=None, split_out=split_out)

    payload = json.loads(split_out.read_text())
    assert payload["version"] == 1
    assert payload["train"] and payload["val"]
```

Also add `import json` at the top of `test_train.py`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd sinter && mise exec -- python -m pytest tests/test_split.py -q`

Expected: collection error or `ImportError` for `Sample`, `stratified_split`, and friends.

- [ ] **Step 3: Implement samples, deduplication, and the stratified split**

In `sinter/src/train_congestion.py`:

1. Add imports: `hashlib`, `math`, `dataclasses.dataclass`.
2. Add `DENSITY_BINS = ((0.0, 0.01), (0.01, 0.02), (0.02, 0.05), (0.05, 0.10), (0.10, math.inf))`.
3. Add the `Sample` dataclass with `density = float(self.y.mean())`, `digest = sample_digest(self.x, self.y)`, and `stratum = stratum_of(self.density)`.
4. `sample_digest` returns `hashlib.sha1(x.tobytes() + y.tobytes()).hexdigest()`.
5. `load_samples`: glob sorted `*.npz`, validate shapes exactly as `load_dataset` does, build `Sample` objects, and keep the first path per digest.
6. `load_dataset` becomes `samples = load_samples(...)` then stacks `s.x`/`s.y`.
7. `stratified_split`: group indices by `sample.stratum`; for each non-empty stratum in ascending order, shuffle with a `np.random.default_rng(seed)` shared across strata, choose `n_val = max(1, round(val_fraction * len(group)))`, capped at `len(group) - 1` when `len(group) > 1`; append the rest to train. Assert train is non-empty.
8. `write_split` writes the JSON shape above with `null` for the open upper bound.
9. `read_split` validates `version == 1`.
10. `indices_from_split` maps `sha1 -> index`, raises `ValueError` naming any missing file/hash, and returns indices in manifest order.
11. In `train`, replace the shuffle-and-slice block with:
    ```python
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
    ```
    If `split_in` is supplied, do not rewrite the split.
12. Add `--val-fraction` (default `0.20`), `--split-in`, `--split-out`, and `--split-only`. `--split-only` loads samples, splits or reads, writes the manifest if given, prints `{"samples": ..., "train": ..., "val": ..., "val_by_stratum": ...}`, and returns before constructing a model.
13. Add `val_by_stratum` to the returned stats so the experiment reports real counts.

- [ ] **Step 4: Run the sinter tests**

Run: `cd sinter && mise exec -- python -m pytest tests -q`

Expected: all tests PASS, including the existing `test_train.py` tests.

- [ ] **Step 5: Commit**

```bash
git add sinter/src/train_congestion.py sinter/tests/test_split.py sinter/tests/test_train.py
git commit -m "feat(sinter): dedupe samples and stratify the train/val split"
```

---

### Task 4: Add the standalone evaluator

**Files:**
- Create: `sinter/src/evaluate_congestion.py`
- Create: `sinter/tests/test_evaluate.py`

**Interfaces:**
- Produces:
  - `stratum_name(density: float) -> str`
  - `dice_score(probs: np.ndarray, targets: np.ndarray, eps: float = 1e-6) -> float`
  - `binary_metrics(probs: np.ndarray, targets: np.ndarray, threshold: float = 0.5) -> dict[str, float]`
  - `evaluate(onnx_path: Path, data_dir: Path, split_path: Path) -> dict`
  - CLI: `python src/evaluate_congestion.py --onnx ... --data ... --split ... [--json-out ...] [--png-out ...]`
- Consumes the split JSON written by Task 3.

- [ ] **Step 1: Write the failing tests**

Create `sinter/tests/test_evaluate.py`:

```python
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
        val.append({"file": f"board_{i}.npz", "density": float(y.mean()), "sha1": sample_digest(x, y)})

    onnx_path = tmp_path / "tiny.onnx"
    export_onnx(CongestionUNet(), onnx_path, np.zeros((1, 3, 256, 256), dtype=np.float32))
    split_path = tmp_path / "split.json"
    split_path.write_text(json.dumps({"version": 1, "val": val}))

    from evaluate_congestion import evaluate

    report = evaluate(onnx_path, data, split_path)

    assert report["boards"] == 2
    assert "global" in report and "strata" in report
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd sinter && mise exec -- python -m pytest tests/test_evaluate.py -q`

Expected: `ModuleNotFoundError: No module named 'evaluate_congestion'`.

- [ ] **Step 3: Implement the evaluator**

Create `sinter/src/evaluate_congestion.py`:

1. `stratum_name` maps densities with the same five labels and edges as `DENSITY_BINS`; import `DENSITY_BINS` from `train_congestion`.
2. `dice_score` is soft Dice on probabilities, matching `model.dice_loss` with `1 - dice`.
3. `binary_metrics` flattens arrays, thresholds at 0.5, and returns `dice`, `iou`, `precision`, `recall`, using 0.0 when a denominator is zero.
4. `indices_from_split_for_eval(split_path, data_dir) -> list[tuple[Path, float]]`: reads the split, loads each listed file, verifies `sample_digest(x, y)` against the manifest, and raises `ValueError` naming the file on a missing file or hash mismatch.
5. `evaluate` opens one `onnxruntime.InferenceSession` with `CPUExecutionProvider`, runs each validation sample with `x[None]` (batch 1), applies sigmoid to the logits, and accumulates:
   - global (all validation pixels): soft Dice, BCE, thresholded Dice/IoU/precision/recall, mean predicted on copper and on empty;
   - per-board Dice;
   - per-stratum metrics keyed by `stratum_name(density)`.
6. Return a dict with `model`, `split`, `boards`, `global`, `strata`, `per_board`. Write JSON if `--json-out`; write the signed-error and calibration plot if `--png-out`.
7. `main` uses `argparse` with `--onnx`, `--data`, `--split`, `--json-out`, `--png-out`.

- [ ] **Step 4: Run the evaluator tests and the full sinter suite**

Run: `cd sinter && mise exec -- python -m pytest tests/test_evaluate.py -q`
Expected: PASS.

Run: `cd sinter && mise exec -- python -m pytest tests -q`
Expected: full suite PASS.

- [ ] **Step 5: Commit**

```bash
git add sinter/src/evaluate_congestion.py sinter/tests/test_evaluate.py
git commit -m "feat(sinter): add independent congestion evaluator"
```

---

### Task 5: Re-export, retrain, re-evaluate, and run the sparse A/B

**Files:**
- Create: `eval/ab/board-12.json`
- Create: `eval/ab/board-6.json`
- Create: `docs/superpowers/specs/2026-11-23-dataset-integrity-results.md`
- Generated (not committed): `sinter/data_repaired/`, `sinter/checkpoints/congestion_v1_repaired.onnx`, `sinter/checkpoints/congestion_v1_repaired.split.json`, `eval/ab/out/`.

**Interfaces:**
- Consumes Tasks 1-4.
- Produces the evidence for the go/no-go decision on the prior.

- [ ] **Step 1: Re-export the repaired dataset**

Run:

```bash
cd ferrite
cargo run --release -- export-dataset \
  --in-dir ../sinter/boards \
  --out-dir ../sinter/data_repaired \
  --json > ../sinter/checkpoints/export_repaired.json
```

Expected: `boards + skipped == visited`, and no exported sample has an empty pad channel. Audit with:

```bash
cd sinter
mise exec -- python - <<'PY'
import glob, hashlib, numpy as np
files = sorted(glob.glob("data_repaired/*.npz"))
hashes = set()
empty = 0
for path in files:
    with np.load(path) as d:
        x, y = d["x"], d["y"]
    hashes.add(hashlib.sha1(x.tobytes() + y.tobytes()).hexdigest())
    empty += int(x[0].max() == 0)
print({"files": len(files), "unique": len(hashes), "empty_pad": empty})
assert empty == 0
assert len(hashes) == len(files)
PY
```

Record the printed counts.

- [ ] **Step 2: Write the sparse A/B designs and verify they compile**

Create `eval/ab/board-12.json` from the real parts bin: 12 parts (ESP32 module, USB-C, three 0402 resistors, three 0402 capacitors, LED, tactile switch, plus one extra passive) and 10 nets (5V, 3V3, GND, USB_DP, USB_DM, EN, BOOT, LED_A, KEY, UART_TX). Create `eval/ab/board-6.json` with 6 parts and 5 nets on a 40x30 mm board. Use only pad numbers present in the referenced `.kicad_mod` files under `ferrite/parts/footprints/`.

Verify:

```bash
mkdir -p /tmp/ab
cd ferrite
cargo run --release -- new --design ../eval/ab/board-12.json --bin parts --out /tmp/ab/board-12.kicad_pcb
cargo run --release -- new --design ../eval/ab/board-6.json --bin parts --out /tmp/ab/board-6.kicad_pcb
```

Expected: both print `compiled ... ->`, and each output parses.

- [ ] **Step 3: Create the evaluation split and score old v1**

Run locally (CPU is fine for split creation and ONNX inference):

```bash
cd sinter
mise exec -- python src/train_congestion.py \
  --data data_repaired \
  --split-only \
  --val-fraction 0.20 \
  --split-out checkpoints/congestion_v1_repaired.split.json

mise exec -- python src/evaluate_congestion.py \
  --onnx checkpoints/congestion_v1.onnx \
  --data data_repaired \
  --split checkpoints/congestion_v1_repaired.split.json \
  --json-out checkpoints/eval_v1_old_on_repaired.json \
  --png-out checkpoints/eval_v1_old_on_repaired.png
```

Expected: the split prints at least 10 validation boards in the `<2%` strata combined; the evaluator writes JSON. Record old-v1 `global` and `strata` metrics.

- [ ] **Step 4: Retrain the unchanged v1 recipe on repaired data**

Sync code and data, verify CUDA, then train. Use the existing `.venv/bin/python` directly: `uv run`/`uv sync` would reinstall the lockfile's CUDA 13 torch and destroy the working cu128 install.

```bash
rsync -avz sinter/src/ sinter/tests/ sinter/pyproject.toml sinter/uv.lock \
  ben@10.0.1.200:~/ferrite-sinter/
rsync -avz sinter/data_repaired/ ben@10.0.1.200:~/ferrite-sinter/data_repaired/
rsync -avz sinter/checkpoints/congestion_v1_repaired.split.json \
  ben@10.0.1.200:~/ferrite-sinter/checkpoints/

ssh ben@10.0.1.200 'cd ~/ferrite-sinter && \
  .venv/bin/python -c "import torch; assert torch.cuda.is_available(); print(torch.cuda.get_device_name(0))" && \
  .venv/bin/python src/train_congestion.py \
    --data data_repaired \
    --split-in checkpoints/congestion_v1_repaired.split.json \
    --out checkpoints/congestion_v1_repaired.onnx \
    --epochs 40 --batch-size 16 --lr 1e-3 \
    --plot-out checkpoints/diagnostics_repaired.png'
```

Expected: CUDA device name prints, training completes 40 epochs, and the ONNX export passes its shape/checker assertions.

- [ ] **Step 5: Pull the model and score it on the identical split**

```bash
scp ben@10.0.1.200:~/ferrite-sinter/checkpoints/congestion_v1_repaired.onnx \
    ben@10.0.1.200:~/ferrite-sinter/checkpoints/diagnostics_repaired.png \
    sinter/checkpoints/
cp sinter/checkpoints/congestion_v1_repaired.onnx ferrite/assets/
cd sinter
mise exec -- python src/evaluate_congestion.py \
  --onnx checkpoints/congestion_v1_repaired.onnx \
  --data data_repaired \
  --split checkpoints/congestion_v1_repaired.split.json \
  --json-out checkpoints/eval_v1_repaired.json \
  --png-out checkpoints/eval_v1_repaired.png
```

Expected: JSON written for both checkpoints. Compare `global.dice`, `global.iou`, `global.bce`, and each stratum's Dice.

- [ ] **Step 6: Run the sparse placement A/B**

For each board and each placement mode, use the same seed, then route both with `--no-ml`:

```bash
cd ferrite
for board in board-12 board-6; do
  cargo run --release -- place --in /tmp/ab/$board.kicad_pcb \
    --out /tmp/ab/$board-noml.kicad_pcb --no-ml --seed 7 --json \
    > /tmp/ab/$board-noml-place.json
  FERRITE_MODEL_PATH=assets/congestion_v1_repaired.onnx \
    cargo run --release -- place --in /tmp/ab/$board.kicad_pcb \
    --out /tmp/ab/$board-ml.kicad_pcb --seed 7 --json \
    > /tmp/ab/$board-ml-place.json
  cargo run --release -- route --in /tmp/ab/$board-noml.kicad_pcb \
    --out /tmp/ab/$board-noml-routed.kicad_pcb --no-ml --json \
    > /tmp/ab/$board-noml-route.json
  cargo run --release -- route --in /tmp/ab/$board-ml.kicad_pcb \
    --out /tmp/ab/$board-ml-routed.kicad_pcb --no-ml --json \
    > /tmp/ab/$board-ml-route.json
done
```

Expected: 8 JSON files. Confirm the prior actually loaded: each `*-ml-place.json` must report `hotspot > 0` (a missing `FERRITE_MODEL_PATH` silently falls back to no model and would make the A/B meaningless). Compare HPWL, routed nets, wirelength, and vias per board. The prior must not make HPWL or routed wirelength worse on either board; a win on both is the bar for further investment.

- [ ] **Step 7: Write the results and verify the whole change**

Write `docs/superpowers/specs/2026-11-23-dataset-integrity-results.md` with:
- export counts and skip reasons;
- split counts by stratum;
- old-v1 vs repaired-v1 metrics table (global and per stratum);
- A/B table for both boards;
- the go/no-go conclusion against the design's criteria.

Run final verification:

```bash
cd ferrite && cargo test --release && cargo clippy --all-targets
cd ../sinter && mise exec -- python -m pytest tests -q
```

Expected: Rust suite PASS, clippy clean, sinter suite PASS.

- [ ] **Step 8: Commit**

```bash
git add eval/ab/board-12.json eval/ab/board-6.json \
  docs/superpowers/specs/2026-11-23-dataset-integrity-results.md
git commit -m "docs: record repaired-data v1 re-evaluation"
```
