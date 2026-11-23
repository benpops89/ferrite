# ferrite — Manufacturable Boards (DRC Verifiability) Design Doc

Date: 2026-11-23
Status: awaiting approval

## Intent & Why

The user designs hobbyist MCU boards in ferrite and wants to open the result in
KiCad and send it to JLCPCB for fabrication + assembly **without hand-fixing the
output**. The concrete first board is a **3-key vertical macropad**: three MX
switches in Kailh hotswap sockets, a USB-C connector for power + data, and an
RP2040 built directly onto the PCB (no breakout module).

Today ferrite's output is not manufacturable, regardless of how well it routes:

- KiCad 10.0.8 **cannot open** a ferrite board at all (writer bug).
- Once the writer bug is worked around, the routed board fails KiCad's own DRC
  with shorts, clearance violations, sub-minimum vias, and a few unrouted nets.
  A fab rejects shorts/clearance, and unrouted nets mean the board does not work.

The goal of this work is the **correctness** side of "manufacturable": KiCad
loads the board and its own DRC reports zero shorts, zero clearance violations,
and zero unconnected nets. Routing *quality* on sparse boards (via-spam,
detours) is a separate, later concern — see Non-Goals.

## Current state (verified by the prior session)

- Repo `$HOME/github/ferrite`, branch `main` @ `2205a16`, working tree clean, no
  git remote. Routing-recovery work is merged and verified (173 tests pass,
  clippy clean apart from one pre-existing build-script warning about the absent
  ONNX asset).
- The full pipeline exists: `new` → `place` → `route` → `gate` → `export`.
  `gate.rs` already drives `kicad-cli pcb drc` and returns a pass/fail summary
  (pass = 0 unconnected / 0 errors / 0 shorts / 0 clearance). `export.rs`
  already emits JLCPCB gerbers/drill/BOM/CPL. `gate` cannot currently run on
  ferrite's own output because of the writer bug below.
- `route-suite` exists with quick/full manifests and committed baselines
  (`eval/routing/`). A `--gate` flag that runs kicad-cli per board is future
  work.

## Goals

1. **KiCad opens ferrite boards.** The board writer stops emitting illegal nodes
   inside embedded footprints (see Findings), so `kicad-cli pcb drc` runs on
   ferrite output with no post-processing script.
2. **Zero shorts, zero clearance, zero unconnected** (KiCad's own DRC) on the
   macropad-shaped board and on the existing A/B boards. Mask/silk overlap
   warnings are a later cosmetic pass, not part of this gate.
3. **A DRC gate in the loop.** `route-suite --gate` (or equivalent) runs
   kicad-cli per board and reports DRC counts in JSON, so every future change is
   scored against KiCad, not a ferrite-internal check.
4. **Milestone 2:** a fully manufacturable 3-key macropad — parts bin grown to
   include flash, a 3.3 V regulator, a crystal, the Kailh hotswap socket, and an
   MX switch — produced through the normal workflow and ready to order.

## Non-Goals

- **A full ML router.** The "engine-grounded RL/BC router" direction (PCBWorld,
  CADET/RouteDemos) is a research project with an uncertain timeline. It targets
  routing *quality* on sparse boards, not the correctness bugs blocking
  manufacturability. Deferred; revisit only if the current router provably
  cannot complete the user's boards after this work.
- **Retraining or changing the v1 density prior.** The ONNX contract, `ml.rs`,
  and the `--no-ml` path are untouched.
- **Schematic generation** (unchanged from the original design — JLCPCB needs
  gerbers + BOM + CPL, not a schematic).
- **Impedance-controlled / differential-pair / BGA routing** (unchanged).
- **A general "write any KiCad 10 board" compatibility task.** The writer fix is
  scoped to the embedded-footprint nodes that block loading (see Findings). If
  kicad-cli still refuses after that fix, that is a debugging task, not a scope
  expansion.
- **Fixing mask/silk overlap warnings or courtyard overlaps.** Mask/silk and
  placement-courtyard issues are recorded but not gating; they are a later pass.

## Anti-Goals

- Boards that pass `ferrite gate` but fail at the fab (the #1 thing to prevent).
- Forcing the user to hand-edit S-expressions or run a post-processing script to
  make KiCad load or pass DRC.
- "Fixing" the clearance bug by silently relaxing the design rules (e.g. setting
  clearance to 0) so DRC passes while real copper is still too close.

## Constraints

- KiCad **10.0.8** at `/usr/bin/kicad-cli` is the DRC authority. Never
  reimplement clearance in ferrite.
- Pure-Rust board writer/compiler; fix at the source, never a cleanup script.
- Design rules stay hobbyist-safe (0.2 mm track/clearance, per the original
  design) unless a specific board genuinely needs a narrower track for pad
  escape (neck-down), which is a deliberate, documented exception.
- ML inference stays `tract-onnx`, `--no-ml` still works, ONNX contract
  unchanged.
- Benchmark baselines in `eval/routing/` are outcome comparisons, not
  byte-reproducible from old binaries. A clearance fix will change outcomes and
  requires re-baselining.
- No git remote; merging is local. Work happens in a git worktree, not on
  `main`.
- Cargo target dir is the workspace root (`../target/release/ferrite` from
  `ferrite/`). `sinter/boards/` is gitignored; symlink it in new worktrees.

## Approaches

**Correctness-first (picked).** Fix, in order: writer sanitization → via sizes →
clearance model → pad escape/neck-down (as needed to reach 0 unconnected) →
wire the DRC gate → re-baseline. Validate against a macropad-shaped netlist and
the existing A/B boards. This is deterministic, near-term, and is the only path
that unblocks "board in KiCad."

**ML-first (rejected for now).** Start the sparse-board ML diagnosis and move
toward an engine-grounded router. Rejected because: it cannot help until the
board loads in KiCad and passes DRC (writer + clearance are prerequisites), and
it is a research bet when a deterministic path is available. Its cheap first
step (route a representative board and categorize failures) is folded into this
work's validation rather than becoming a project of its own.

**Gate: "no new DRC errors vs baseline" (rejected).** That is a
benchmark-regression bar, not a manufacturability bar. A board can have "no new
errors" and still be unshippable. The gate is absolute on the target boards:
0 shorts / 0 clearance / 0 unconnected.

## Decisions (as agreed)

- First board: **3-key vertical macropad**, MX switches in **Kailh hotswap
  sockets**, **USB-C** for power + data.
- **MCU = RP2040** (native USB; already in the parts bin and already the
  existing A/B test-board MCU). Alternatives considered: ESP32-S3-WROOM-1
  (native USB, also in bin) and nRF52840 (overkill, not in bin).
- **No diodes, no matrix.** Three keys wire directly: each switch's two contacts
  to GND and its own GPIO (internal pull-up, active-low). Diodes only prevent
  matrix ghosting, which a 3-key direct-wire layout does not have.
- **Gate = KiCad loads + 0 shorts + 0 clearance + 0 unconnected** on the
  macropad and the A/B boards.
- **Two milestones** (below). Correctness code first, real board second.

My calls (check while reading; override if wrong):

- Writer fix is scoped to **embedded footprints only** (remove `(version)`,
  `(generator)`, `(generator_version)` from embedded `.kicad_mod` content).
- **Correctness wins over completion** on the benchmark corpus: after the
  clearance fix, completion may drop, and the baseline is regenerated. The
  macropad gate (0 unconnected) keeps the completion gap honest on the user's
  own board.
- **Pre-existing copper rip:** for milestone 2 the board is generated fresh by
  `ferrite new`, so rip is safe. For the benchmark re-baseline, preserve current
  rip behavior unless it blocks the gate.

## Milestones

### Milestone 1 — Correctness (code)

Test vehicle: the existing `eval/ab/board-12.json` (RP2040 + USB-C + tactile
switch + passives) is the macropad stand-in for milestone 1 — it exercises the
same RP2040 0.4 mm-pitch QFN escape and USB-C shield-pad path as the macropad.
The MX and hotswap footprints are added in milestone 2; they do not change the
correctness bugs.

1. **Writer sanitization** — embedded footprints lose the three illegal node
   kinds; add a fixture test asserting kicad-cli can load a ferrite board.
2. **Via sizes** — raise `VIA_MM`, `VIA_DRILL_MM`, `PLANE_VIA_MM`,
   `PLANE_VIA_DRILL_MM` to meet KiCad's minimums (≥ 0.5 mm / 0.3 mm).
3. **DRC gate in the loop** — `route-suite --gate` runs kicad-cli per board and
   reports DRC counts in JSON.
4. **Clearance model** — fix the per-obstacle inflation (see Findings) so KiCad
   DRC reports 0 shorts / 0 clearance, then re-baseline the suite.
5. **Pad escape / neck-down** — as needed to reach 0 unconnected on the
   RP2040's 0.4 mm-pitch QFN on the macropad board.

Acceptance: kicad-cli opens board-12 and reports 0 shorts / 0 clearance /
0 unconnected; the A/B boards show 0 shorts / 0 clearance; suite re-baselined;
tests + clippy clean.

### Milestone 2 — The real macropad

Grow the parts bin (Kailh hotswap socket, MX switch, 3.3 V regulator, SPI flash,
12 MHz crystal — each with a datasheet-justified LCSC number), produce the full
design through the stage-gated workflow, `gate` passes, `export` produces
JLCPCB files, and order it.

## Known findings for the builder

From the prior session's manual experiment (trust, but re-verify against
`ferrite/src/router.rs` and `compile.rs`):

1. **Writer bug:** embedded `.kicad_mod` content keeps footprint-level
   `(version …)`, `(generator …)`, `(generator_version …)` nodes, which are
   valid in a footprint library file but not inside a board's `(footprint …)`.
   Removing those three node kinds lets KiCad 10.0.8 load the board.
2. **Clearance model is ~0.1 mm too tight.** Obstacles are inflated by
   `(TRACK_MM + CLEARANCE_MM) / 2 = 0.2 mm` in `ferrite/src/router.rs`. Two
   0.2 mm tracks need 0.4 mm centre-to-centre for 0.2 mm edge clearance. The
   correct inflations are approximately: track↔track 0.4 mm, track↔pad 0.3 mm
   (`CLEARANCE + TRACK/2`), track↔via ~0.5 mm (this last changes with the via
   size). This is why DRC reports 0.035–0.1 mm actual clearances.
3. **Via geometry below minimums:** generated vias are 0.45 mm dia / 0.20 mm
   drill; the board minimum is 0.5 / 0.3. Constants in `ferrite/src/router.rs`.
4. **Some shorts are not the clearance bug:** e.g. the USB-C footprint's no-net
   shield pad `J1.B9`. Mechanical/shield pad geometry must be checked
   separately; do not assume all shorts vanish with the clearance fix.
5. **48 `start-blocked` failures** point at pad escape/neck-down and
   pre-existing-copper rip — the completion side of milestone 1 item 5.

## What's left to the builder

- The exact writer fix location and shape (where footprints are embedded in
  `compile.rs`/writer), and the fixture test that runs kicad-cli.
- Concrete new via sizes (≥ 0.5 mm / 0.3 mm, matched to a real fab capability).
- The precise corrected clearance/inflation model, verified against KiCad DRC
  rather than assumed.
- The neck-down mechanism for 0.4 mm-pitch QFN escape (track width/clearance
  local to the pad fanout, and where it is allowed).
- How `route-suite --gate` reports per-board DRC counts and how it integrates
  with the existing baselines.
- Milestone 2 part selection: LCSC numbers + footprints for the hotswap socket,
  MX switch, 3.3 V regulator, flash, and crystal, justified against datasheets
  per the parts-bin convention.
