# Manufacturable Boards — Milestone 1 (Correctness) Results

Date: 2026-11-23
Status: Milestone 1 code complete; full connectivity deferred to the neck-down
follow-up. Milestone 2 (real macropad) not started.

Spec: `2026-11-23-manufacturable-boards-design.md`
Plan: `../plans/2026-11-23-manufacturable-boards.md`

## What shipped

1. **Writer sanitization** (`ferrite/src/compile.rs`). Embedded footprints no
   longer carry `(version …)`, `(generator …)` or `(generator_version …)`.
   Re-verification showed KiCad 10.0.8 tolerates `version` and `generator` but
   refuses the whole board on `generator_version`; all three are stripped.
   `tests/writer_sanitize.rs` pins the node kinds and asserts kicad-cli can
   load a compiled board.
2. **Via geometry** (`ferrite/src/router.rs`). Generated and plane-fanout vias
   are now 0.5 mm / 0.3 mm (was 0.45/0.2 and 0.4/0.2).
3. **Clearance model** (`ferrite/src/router.rs`). Obstacles are inflated per
   obstacle type:
   - track centreline keep-out: `TRACK + CLEARANCE` = 0.4 mm
   - pad copper edge keep-out: `CLEARANCE + TRACK/2` = 0.3 mm
   - around a via for a track: `VIA/2 + CLEARANCE + TRACK/2` = 0.55 mm
   - around a pad for a via: `VIA/2 + CLEARANCE` = 0.45 mm
   - via-to-via: `VIA + CLEARANCE` = 0.7 mm
   Keep-outs block only cells strictly inside the inflated shape, so a
   centreline exactly at the minimum clearance (the only lane out of a 0.4 mm
   QFN) stays legal.
4. **Per-net obstacle sets.** `route_job` now builds the obstacle set from
   scratch for the net being routed instead of cloning a shared set and
   unpainting the net's own pads. Unpainting was erasing adjacent foreign pads'
   keep-outs at fine pitch, which was the source of the remaining pad-to-track
   shorts.
5. **Via-aware routing.** Vias are obstacles for tracks and layers changes are
   forbidden where a 0.5 mm via would violate clearance.
6. **Fine-pitch pad fanout.** A short escape stub is reserved outward from every
   pad whose narrow side is ≤ 0.22 mm before other nets route, so a QFN pad's
   only exit cannot be sealed by an earlier net.
7. **DRC gate.** `ferrite route-suite --gate` writes each routed board and runs
   `kicad-cli pcb drc`, reporting `drc` counts in JSON and exiting non-zero if a
   board fails. `gate.rs` maps KiCad findings to the design's gate: shorts,
   `clearance` + `copper_edge_clearance`, and unconnected; severity-`error`
   copper findings count as errors; mask, silk, courtyard and footprint-library
   findings are recorded in KiCad's JSON but do not gate (per the design's
   non-goals).

## Additional root causes found during validation

These were not in the plan, but blocked the writer/clearance goals:

- **Pad copper did not rotate with its footprint.** KiCad stores each pad's
  angle as an absolute board angle. `rewrite_pad_offsets` rotated the pad
  *offset* instead, so pads kept their unrotated shape and DRC reported
  shorts/clearance between wrongly-oriented copper. `set_footprint_at` now
  shifts every pad's absolute angle by the footprint rotation delta; the offset
  stays local, as KiCad requires.
- **`fp_rect` courtyards were ignored.** `parse_courtyard` only read `fp_line`;
  0402/0603 footprints draw their courtyard as `fp_rect`, so the placer sized
  them from pads and packed them against the QFN.
- **Coincident USB-C alias pads.** The USB-C footprint stacks `A1`/`B12`,
  `A4`/`B9`, `A9`/`B4`, `A12`/`B1` at one coordinate. A netlist that names one
  alias left the other as unassigned copper and KiCad reported a short.
  `compile` now binds one physical contact's aliases to one net and errors if
  the netlist assigns two different nets to one contact.
- **A* could arrive at a goal on the wrong layer.** A path ending on B.Cu at an
  F.Cu fanout stub had no via. This is a remaining source of DRC
  `unconnected_items` even when every net is "routed"; see follow-up.
- **`eval/ab/board-6.json` locked its USB-C connector at x = 5 mm**, putting the
  shell off the board and its shield pads 0.18 mm from Edge.Cuts. Moved to
  x = 6 mm, matching board-12.

## Acceptance (KiCad 10.0.8, `new` → `place --seed 7` → `route`)

| Board | KiCad loads | shorts | clearance | unconnected | unrouted nets |
| --- | --- | --- | --- | --- | --- |
| `eval/ab/board-12.json` (macropad stand-in) | yes | **0** | **0** | 9 | 3: EN (goal-blocked), USB_DM, USB_DP (start-blocked) |
| `eval/ab/board-6.json` | yes | **0** | **0** | 4 | 0 |

Remaining DRC findings on both boards are warnings only (`silk_over_copper`,
`silk_overlap`, `track_dangling`), which the design records but does not gate.

The `unconnected_items` on board-6 come from missing vias at path goals (the A*
layer issue above), not from unrouted nets.

`tests/e2e_acceptance.rs` enforces 0 shorts / 0 clearance on board-12. The
full-connectivity assertion is kept as an ignored test,
`board12_is_fully_connected`, so the gap is explicit:

```
$ cargo test --release --test e2e_acceptance -- --ignored
... panicked: unrouted nets remain
```

That is the trigger for the neck-down follow-up described in the plan.

## Benchmark re-baseline

Both baselines in `eval/routing/` were regenerated with the final binary
(`--no-ml`). `drc` is `null` because the baseline runs did not pass `--gate`;
the gate is exercised by `tests/suite.rs` and `tests/cli_route_suite.rs`.

| Suite | metric | before | after |
| --- | --- | --- | --- |
| quick (12) | fully routed | 8 | 6 |
| quick | unrouted nets | 14 | 57 |
| quick | wirelength (mm) | 8054 | 6631 |
| quick | p90 runtime | 2.3 s | 28.5 s |
| quick | timeouts | 0 | 1 |
| full (30) | fully routed | 17 | 11 |
| full | unrouted nets | 54 | 398 |
| full | wirelength (mm) | 44 568 | 33 548 |
| full | p90 runtime | 49.6 s | 133.3 s |
| full | timeouts | 0 | 4 |

**Why completion dropped.** The old router used a 0.2 mm pad inflation, which
routed copper that KiCad correctly flags (≈0.1 mm actual clearance), and its
unpaint bug let paths run through foreign pads at fine pitch. Both are gone.
The boards that dropped hardest are dense fine-pitch parts: `board_027_000`
(1151 pads) went from 8 to 171 unrouted nets with 137 `start-blocked` failures.
Under the current 0.2 mm track with 0.2 mm clearance, a 0.5 mm-pitch BGA pad
array has no legal escape; that is a real design-rule limit, not a regression
to hide.

**Why runtime rose.** Correctness means more searches exhaust instead of
finding an illegal path, and the per-net obstacle build repeats pad/via/segment
painting once per net instead of once per pass. Four boards now hit the
120 s suite timeout. Recovering them is the same neck-down work.

## Follow-up (not in this milestone)

1. **Neck-down / pad escape.** A narrower local track and clearance at the pad
   fanout (e.g. 0.15 mm track, 0.15 mm clearance within one or two grid cells
   of a fine-pitch pad), emitted as a deliberate, documented design-rule
   exception. This is required for a fully connected 0.4 mm QFN macropad and for
   the BGA-class benchmark boards. It should be a separate plan.
2. **Endpoint vias.** Make `commit_paths` add a via when a path ends on a layer
   different from its target pad/stub, fixing the remaining
   `unconnected_items` on boards where every net routed (board-6).
3. **Milestone 2** — the real macropad: Kailh hotswap socket, MX switch, 3.3 V
   regulator, SPI flash and 12 MHz crystal in the parts bin, then
   `new` → `place` → `route` → `gate` → `export` → order.

## Verification

- `cargo test --release`: all tests pass; `board12_is_fully_connected` is
  intentionally ignored (documented above).
- `cargo clippy --release --all-targets`: clean apart from the pre-existing
  build-script warning about the absent ONNX asset.
