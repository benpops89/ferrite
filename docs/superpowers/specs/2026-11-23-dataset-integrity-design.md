# Dataset integrity and v1 re-evaluation — Design

Date: 2026-11-23
Status: awaiting approval

## Intent & Why

v1 of the copper-density prior is weak on sparse hobbyist boards and made a
sparse placement A/B worse (HPWL +15%, routed wirelength +30%). Before changing
the model or its target, we need to know whether v1 was judged on a broken
dataset. Recon found three defects that can produce exactly the observed
under-confident, structureless predictions:

1. **13% of samples have empty inputs.** 66 of 499 `.npz` files have a zero pad
   channel and zero ratsnest channel, but average 10.9% copper (vs 5.9% for the
   rest). Their source boards use KiCad 5's `(module ...)` form, which
   `parse_board` ignores; only `(footprint ...)` is read. The model is trained to
   hallucinate dense copper from an empty board on those samples.
2. **Duplicates and leakage.** The 499 tensors are 413 unique. Under v1's exact
   split, 6 of 49 validation boards are copies of training boards.
3. **Unrepresentative validation.** The random split put only 2 sparse (<2%)
   boards in validation, although the full set has 51. Sparse-board Dice is
   therefore a 2-sample estimate.

The goal is to repair the data path, re-score v1 fairly, and determine whether
the data defects explain its weakness. This is an experiment, not a v2 model
release.

## Goals

- Parse both KiCad 5 `(module ...)` and modern `(footprint ...)` boards.
- Stop exporting samples with no pad signal.
- Stop exporting duplicate source boards; deduplicate tensors defensively in the
  trainer.
- Replace the random split with a deterministic, density-stratified split that
  guarantees sparse validation boards and zero duplicate leakage.
- Save the split manifest so every evaluation and A/B run uses the same held-out
  boards.
- Add a reusable evaluation command reporting Dice, IoU, precision/recall, BCE,
  calibration, and per-density-stratum results.
- Score the existing `congestion_v1.onnx` on the repaired split, then retrain the
  **unchanged v1 recipe** on repaired data and score it on the same split.
- Run a sparse placement A/B with the retrained prior, routing both placements
  with `--no-ml` so only placement differs.

## Non-Goals

- No architecture changes (no layer input, no per-layer output, no new backbone).
- No loss, optimizer, epoch, or augmentation changes.
- No new datasets, scraping, or synthetic sparsification.
- No router changes and no change to the ONNX contract.
- Not making the prior default-on. That decision waits for the A/B result.
- Not re-fetching boards; the 600 downloaded boards are enough.

## Constraints

- One rasterizer shared by training export and live inference; no train/serve
  skew.
- ONNX contract stays `board_grid (1,3,256,256)` → `congestion_logits
  (1,1,256,256)`, opset 17, static batch 1.
- `ferrite` stays dependency-light; prefer existing crates over new ones.
- Training runs on `coruscant` (`ben@10.0.1.200`, RTX 4060 Ti, Python 3.14 venv).
- Old artifacts stay: `congestion_v1.onnx`, `data/` are not overwritten.

## Approaches

1. **Repair and re-export everything (picked).** Fix the parser, add export
   filters/deduplication, rebuild the dataset from `sinter/boards`, retrain the
   v1 recipe, and evaluate on a clean stratified split. Only this approach tests
   whether the data defects caused v1's weakness.
2. **Filter the existing `.npz` set.** Drop the 66 empty-input samples and
   duplicate hashes, then re-split and retrain. Faster, but throws away 66 boards
   (many of them dense), leaves the parser broken for future fetches, and cannot
   tell data loss apart from data repair.
3. **Evaluate only.** Keep the data and model; build a clean deduplicated,
   stratified validation set and score the existing checkpoint. Fastest, but the
   model still carries the empty-input training samples, so it cannot benefit
   from the fixes.

## Design

### 1. Parser: KiCad 5 modules

`parse_board` walks both `footprint` and `module` nodes. A node is parsed once
even if both names appear. `parse_footprint` already reads `fp_text`, `at`,
`pad`, `size`, and `(net N "NAME")`, which are shared by KiCad 5 modules; any
remaining differences get covered by a regression fixture.

Tests (write first):
- A minimal KiCad 5 board with one `(module ...)`, two pads, and a segment
  parses to 1 footprint, 2 pads, and the expected net ids.
- A board with both `module` and `footprint` nodes counts each once.
- Existing modern-board tests keep passing.

### 2. Exporter: reject unlearnable samples, dedupe sources

In `export_one`, after rasterizing:
- Skip with reason `no-pad-signal` if input channel 0 (pads) has no nonzero
  value. Such a sample cannot teach a placement prior and is a symptom of an
  unsupported format.
- Hash the source file bytes (64-bit, existing std hasher) before parsing; skip
  with reason `duplicate-source` when the same board text was already exported.
- Keep the existing outline/aspect/segment/layer filters and report all skip
  counts through `DatasetReport`.

Tensor-level duplicates that survive source deduplication are caught by the
trainer (below). No new Rust dependency is needed.

Tests:
- Two identical source files produce one exported sample and one
  `duplicate-source` skip.
- A board whose pads rasterize to nothing produces no `.npz` and a
  `no-pad-signal` skip.
- A valid board still exports exactly `x (3,256,256)` and `y (1,256,256)`.

### 3. Trainer: dedupe, stratify, record the split

Add a pure `split_dataset(files, densities, val_fraction, seed)` step:
- Deduplicate by SHA-1 of `x.tobytes() + y.tobytes()`; keep the
  lexicographically first filename. Fail loudly if duplicates were expected and
  not removed.
- Bin boards by copper density: `<1%`, `1–2%`, `2–5%`, `5–10%`, `≥10%`.
- Within each bin, shuffle deterministically and take `round(val_fraction * n)`
  boards, with at least one validation board per non-empty bin and at least one
  training board overall.
- Write `split.json` next to the checkpoint: seed, val fraction, stratum edges,
  and the train/val filenames with densities and tensor hashes.
- Assert zero hash intersection between train and validation.

Use `val_fraction = 0.20` (instead of v1's 0.10) so the sparse strata have
usable sample counts; report exact per-stratum counts. Model, loss, optimizer,
epochs, batch size, and augmentation remain v1's.

Tests:
- Duplicate tensors collapse to one sample.
- Every non-empty density stratum appears in validation.
- Re-running with the same seed produces the same split; a different seed
  changes it.
- No tensor hash appears in both splits.
- `split.json` round-trips and matches the arrays actually trained on.

### 4. Evaluator

Add `sinter/src/evaluate_congestion.py`:
- Inputs: ONNX path, data directory, `split.json`, optional output JSON/PNG.
- Runs batch 1 (the contract's static batch).
- Metrics: global Dice, mean per-board Dice, IoU/precision/recall at 0.5, BCE,
  mean predicted probability on copper vs empty cells, and the same metrics per
  density stratum.
- Writes machine-readable JSON plus the signed-error/calibration plot.
- Fails if the split references a missing file or a hash mismatch.

Tests use synthetic arrays to pin the metric definitions (perfect prediction,
all-empty prediction, known Dice/IoU), so no trained model is needed.

### 5. Experiment

1. Export repaired boards to `sinter/data_repaired/` (do not overwrite
   `sinter/data/`). Target: zero `no-pad-signal` samples, zero duplicate hashes.
2. Score existing `checkpoints/congestion_v1.onnx` on the repaired split.
   Report how many of those validation boards were in v1's reconstructed
   training split; old v1 may have seen some, which biases in its favour.
3. Retrain the v1 recipe on `data_repaired/` on `coruscant`, export
   `checkpoints/congestion_v1_repaired.onnx`, and score it on the identical
   split.
4. Sparse A/B: construct a 12-part, 10-net, 50×40 mm hobbyist board from the
   checked-in parts bin (the previous `/tmp` design is gone), and a second
   smaller sparse board. Run `place` with and without the retrained prior using
   the same seed, then `route --no-ml` on both placements. Record HPWL, routed
   nets, total wirelength, vias, and hotspot.

### Success Criteria

Data repair is considered correct when:
- every exported sample has a nonzero pad channel;
- no duplicate tensor hashes remain;
- train/validation hash intersection is empty;
- validation has at least 10 sparse (<2%) boards;
- the Rust suite and sinter tests pass.

The experiment is considered informative when:
- old v1 and repaired v1 are scored on the same clean split;
- the sparse strata have at least 5 validation boards each (report actual
  counts if not);
- the A/B reports both HPWL and routed wirelength on at least two sparse boards.

The prior is **not** promoted to default in this work. If repaired v1 does not
improve sparse Dice and does not avoid regressions in the A/B, the conclusion is
that data repair alone is insufficient and the next step is a v2 design
discussion (target/representation), not more tuning.

## Risks

- KiCad 5 modules may differ in more than the node name; the fixture and a real
  board from `sinter/boards` will reveal it.
- Exact-hash deduplication misses near-duplicates. The split manifest records
  hashes, so the residual risk is visible; near-duplicate detection is out of
  scope.
- CPU training would be slow, but `coruscant` is reachable. The remote venv must
  still report `torch.cuda.is_available() == True` before training.
- 20% validation reduces training data from 499 to roughly 330 unique boards.
  That is a fair price for a trustworthy sparse estimate; report absolute
  counts.

## Left to the Builder

- Exact hash implementation in Rust and Python, as long as both are stable and
  documented in `split.json`.
- Stratum edges (the five bins above) and the tie-breaking order within a bin.
- The two A/B board definitions, kept small enough to route quickly.
- Whether the evaluator lives as a script or gains a small CLI wrapper.
