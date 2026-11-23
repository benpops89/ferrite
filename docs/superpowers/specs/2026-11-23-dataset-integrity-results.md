# Dataset Integrity and v1 Re-evaluation — Results

Date: 2026-11-23
Design: `2026-11-23-dataset-integrity-design.md`
Plan: `docs/superpowers/plans/2026-11-23-dataset-integrity.md`
Branch: `fix/dataset-integrity` (stacked on `db58248`)

## Verdict

Data repair made the model measurably better on every density stratum, but the
prior still makes sparse-board routing worse. **Do not enable the prior by
default.** The next step is a v2 design discussion about the target and
representation, not more tuning of this checkpoint.

## Data repair

Re-export of the 600 downloaded boards:

| Outcome | Count |
| --- | ---: |
| Exported samples | 412 |
| `duplicate-source` | 98 |
| `too-few-segments` | 34 |
| `no-outline` | 31 |
| `extreme-aspect` | 14 |
| `unparseable` | 5 |
| `zero-area-outline` | 5 |
| `no-pad-signal` | 1 |
| **Visited** | **600** |

Audit of `sinter/data_repaired/`:

- 412 files, 412 unique tensor hashes, **0 samples with an empty pad channel**
  (previously 66/499).
- Density strata: `<1%` 10, `1–2%` 33, `2–5%` 192, `5–10%` 124, `≥10%` 53.

KiCad 5 `(module ...)` boards now parse; the 66 empty-input samples from v1 are
gone. One board still has no pad signal (off-board/unsupported placement) and is
correctly skipped rather than trained on.

### Parser performance bug found during export

The first re-export stalled at ~5.6 s/board. Root cause: `sexp::parse_quoted`
called `str::from_utf8` on the entire remaining file for every character of every
quoted string, making parsing quadratic. Fixing it to decode one UTF-8 character
per step reduced `board_470` export from **55.7 s to 0.15 s**. A 128 KiB quoted
atom regression test now guards it.

## Split

`congestion_v1_repaired.split.json`: 412 unique samples, 310 train / 102
validation, seed 0, stratified by copper density.

| Stratum | Validation boards |
| --- | ---: |
| `<1%` | 2 |
| `1–2%` | 8 |
| `2–5%` | 48 |
| `5–10%` | 31 |
| `≥10%` | 13 |

Sparse validation (<2%) = 10 boards, meeting the design criterion. The 20%
split produced 9, so validation fraction was raised to 0.25 for both models.

## Old v1 vs repaired v1 (same 102 held-out boards)

Both checkpoints scored with `evaluate_congestion.py` on the identical split.

| Metric | Old v1 | Repaired v1 |
| --- | ---: | ---: |
| Global Dice @0.5 | 0.298 | **0.320** |
| IoU @0.5 | 0.175 | **0.191** |
| Precision @0.5 | **0.370** | 0.335 |
| Recall @0.5 | 0.250 | **0.307** |
| Soft Dice | 0.259 | **0.267** |
| BCE | **0.178** | 0.181 |
| Predicted on copper | 0.273 | **0.306** |
| Predicted on empty | **0.049** | 0.058 |
| Mean per-board Dice | 0.197 | **0.213** |

Per-stratum mean per-board soft Dice:

| Stratum | Boards | Old v1 | Repaired v1 |
| --- | ---: | ---: | ---: |
| `<1%` | 2 | 0.231 | **0.320** |
| `1–2%` | 8 | 0.088 | **0.103** |
| `2–5%` | 48 | 0.148 | **0.166** |
| `5–10%` | 31 | 0.265 | **0.274** |
| `≥10%` | 13 | 0.281 | **0.288** |

Repaired v1 was trained for 40 epochs, batch 16, lr 1e-3, 310 boards, on CUDA
(RTX 4060 Ti). Train loss 0.9015, val loss 0.9141, 534,649 parameters — the same
architecture and recipe as v1.

**Caveat:** 94 of the 102 new validation boards were in old v1's reconstructed
training split (old v1 was not deduplicated or stratified). Old v1 therefore had
a leakage advantage, yet repaired v1 still scores higher. The comparison is
conservative in repaired v1's favour only in the sense that the old number is
flattered.

Interpretation: repairing the data recovered real signal, especially in the
`<1%` and `1–2%` strata, and lifted recall. Precision and BCE got slightly worse:
the repaired model predicts more copper, which is what sparse boards needed, but
it is still not well calibrated on empty cells.

## Sparse placement A/B

Both placements use seed 7. Both routed placements use `--no-ml`, so only the
placement differs. `hotspot > 0` on both prior runs confirms the model loaded.

| Board | Mode | HPWL (mm) | Routed | Wirelength (mm) | Vias |
| --- | --- | ---: | ---: | ---: | ---: |
| 12 parts / 10 nets, 50×40 | no prior | 95.99 | **10/10** | **142.84** | 0 |
| 12 parts / 10 nets, 50×40 | repaired prior | **93.17** | 9/10 | 209.69 | 0 |
| 6 parts / 5 nets, 40×30 | no prior | 29.23 | **5/5** | **49.91** | 0 |
| 6 parts / 5 nets, 40×30 | repaired prior | **25.62** | 4/5 | 58.00 | 0 |

The prior improves HPWL on both boards (−2.9%, −12.4%) but loses a routed net on
each and increases copper on the nets it does route. This fails the design's bar
("HPWL and routed wirelength no worse") on the routing side. The A/B boards use
the 7×7 RP2040 because the ESP32 module's RF courtyard is larger than the
50×40 outline and made the first board unroutable regardless of placement.

## Conclusion

1. The data defects were real and worth fixing: 66 empty-input samples, 86
   duplicate maps, and a random split with 2 sparse validation boards.
2. Repairing them raises v1's Dice on every stratum, including sparse boards,
   and removes the "copper from nothing" training signal.
3. The resulting prior is still not safe for sparse boards: it improves HPWL but
   makes routing completion and wirelength worse on both A/B boards.
4. Keep the prior opt-in and unembedded by default. v2 should revisit the target
   (routability or routing cost rather than existing-copper density) and the
   input representation (layers and net connectivity), not just train longer.

## Reproduction

```bash
# Re-export (412 boards, all with pad signal, no duplicates)
cd ferrite
cargo run --release -- export-dataset --in-dir ../sinter/boards \
  --out-dir ../sinter/data_repaired

# Split (val_fraction 0.25)
cd ../sinter
mise exec -- python src/train_congestion.py --data data_repaired --split-only \
  --val-fraction 0.25 --split-out checkpoints/congestion_v1_repaired.split.json

# Score an existing checkpoint on that split
mise exec -- python src/evaluate_congestion.py --onnx checkpoints/congestion_v1.onnx \
  --data data_repaired --split checkpoints/congestion_v1_repaired.split.json

# Retrain on coruscant with the existing venv (do not run `uv sync`)
ssh ben@10.0.1.200 'cd ~/ferrite-sinter && .venv/bin/python src/train_congestion.py \
  --data data_repaired --split-in checkpoints/congestion_v1_repaired.split.json \
  --out checkpoints/congestion_v1_repaired.onnx \
  --epochs 40 --batch-size 16 --lr 1e-3'
```

The full A/B commands are in Task 5 of the plan. Raw result JSON lives under
`sinter/checkpoints/eval_v1_*.json` (gitignored); the A/B JSON is regenerable
with the same seeds.
