# ferrite — Design Doc

Date: 2026-11-21
Status: awaiting approval

## Intent & Why

`ferrite` is a personal tool for someone getting into electronics who has no KiCad
experience and wants to generate manufacturable PCBs for their own projects — MCU
boards (ESP32-WROOM modules, RP2040, nRF52840), for Home Assistant devices and macro
pads — ordered from JLCPCB with SMT assembly.

The workflow is agent-driven: an LLM coding agent (Claude Code, Cursor, etc.) does the
design thinking, and `ferrite` does the geometry. The core insight: **LLMs are good at
declaring *what* to build (which parts, which connections) and bad at spatial detail
(coordinates, clearance, routing).** So `ferrite` is a *PCB compiler* — it takes a
**netlist + parts bin + design rules** and produces a routed, DRC-clean, JLCPCB-ready
board. The agent's only upstream deliverable is the netlist, which is the one artifact
an LLM can write reliably.

It is a single self-contained Rust binary with zero runtime dependencies (no Python, no
external `.so`), which also embeds and installs its own `SKILL.md` so agents can be
configured from the binary itself.

## Goals

- `ferrite new` — compile a netlist + curated parts bin into a valid `.kicad_pcb`.
- `ferrite place` — simulated-annealing placement with locked anchors.
- `ferrite route` — ML-biased octilinear pathfinder + Steiner routing, with honest
  bottleneck reporting where routing can't complete.
- `ferrite gate` — run `kicad-cli` DRC, return a clean pass/fail JSON summary.
- `ferrite export` — emit JLCPCB-ready gerbers, drill, BOM, and pick-and-place files.
- `ferrite parts` — offline JLCPCB parts search (stock, Basic/Extended), optional live
  per-part stock check.
- `ferrite skills install` — install the embedded `SKILL.md` for a target agent.
- 2-layer boards, and 4-layer with dedicated power/ground planes.
- An embedded ML **copper-density prior** (not "congestion"), trained on
  `bshada/open-schematics`, inferred via `tract-onnx`.

## Non-Goals (v1)

- **Schematic generation.** JLCPCB assembly needs gerbers + BOM + CPL, not a schematic;
  BOM/CPL come from the netlist + bin. Revisit later if a schematic is wanted for review.
- **Impedance-controlled / differential-pair routing, BGA escape, RF trace routing.**
  All target modules (ESP32-WROOM, nRF52840 modules, RP2040 QFN) have integrated
  antennas/transceivers and run USB at full speed (12 Mbps), so none of this is needed.
- **Interactive GUI.** This is a CLI for agents (structured JSON out) and occasionally a
  human (interactive `skills install` only).
- **Routing arbitrary dense boards.** The bar is "your hobbyist boards route clean,"
  not "every KiCad demo board routes to 0 DRC."
- **Firmware and dev-plan authoring are agent artifacts, not ferrite code.** SKILL.md
  stages 07–08 (`firmware/pins.h`, `docs/DEVPLAN.md`) are produced by the agent from the
  netlist/pinout; ferrite's only role there is the netlist as the source of truth.

## Anti-Goals (failure even if it "works")

- Emitting boards that pass `ferrite gate` but fail at the fab — footprint mismatch,
  out-of-stock parts, wrong CPL rotations. This is the #1 thing to prevent.
- Forcing the user to hand-edit S-expressions or fix DRC by hand.
- An ML prior that *hurts* routing on sparse hobbyist boards (domain shift from dense
  professional training data).

## Constraints

- KiCad 8/9/10 `.kicad_pcb` S-expression format, parsed and surgically rewritten in
  pure Rust.
- `kicad-cli` (native or Flatpak) on Pop!_OS for DRC and fab export. Ferrite never
  requires the KiCad GUI.
- ML inference via `tract-onnx` (pure Rust), ONNX opset 17, static shapes, model
  embedded via `include_bytes!`.
- JLCPCB parts data from `cdfer/jlcpcb-parts-database` (Basic+Preferred CSV default,
  optional in-stock SQLite). The JLCPCB Open Platform API has **no search endpoint**
  (search is local); the API is only for per-part live stock. **JLCPCB assembly stock ≠
  LCSC retail stock**; assembly stock is authoritative for PCBA.
- Rust 1.100 and Python 3.14 (package-managed by `uv`) pinned in the workspace `mise.toml`.

## Workspace Layout

```
/home/ben/github/ferrite/          # workspace root
├── ferrite/                       # Rust crate (Cargo.toml, src/, tests/, assets/, skills/, parts/)
├── sinter/             # Python uv project (pyproject.toml, src/, tests/)
├── docs/
├── SPEC.md
└── mise.toml                      # rust 1.100, python 3.14, uv
```

The two toolchains are siblings. The Rust crate's `include_str!`/`include_bytes!`
resolve to `../skills/...` and `../assets/...` inside `ferrite/`.

## Approaches

1. **Board creation** — how the `.kicad_pcb` comes into existence:
   - *(a) Agent writes S-exprs directly:* rejected — verbose, version-sensitive, full of
     UUIDs and footprint-specific pad numbering; the exact detail work we're keeping out
     of the LLM's hands.
   - *(b) KiCad in the loop (schematic → netlist import):* rejected — needs a schematic
     to exist first (hardest thing for an LLM to write), plus GUI/machinery.
   - *(c) Template board:* rejected — rigid, fights the "any board" goal.
   - **Picked: `ferrite new` compiles a netlist + bin into a board.** The agent writes a
     small schema-validated JSON; ferrite owns all S-expr generation.

2. **Rasterizer resolution** — 128 vs 256 vs adaptive:
   - **Picked: `GRID_SIZE = 256`, one shared constant** (in rasterizer, trainer, and
     tract input fact). On 50–100mm boards that's ~0.2–0.4mm/pixel — still coarse next
     to the 0.05mm router grid, but the model is a *prior*, not a constraint.

3. **Parts data** — build-from-scratch vs leverage existing:
   - **Picked: leverage `cdfer/jlcpcb-parts-database`.** Default to the ~3MB
     Basic+Preferred CSV (steers toward no-loading-fee parts); optionally the in-stock
     SQLite for fuller search; optional live per-part check via Open Platform API.

4. **ML framing** — "congestion" vs "copper-density prior":
   - **Picked: copper-density prior.** Trained (pads + ratsnest) → (existing copper).
     It's a soft bias, disableable via `--no-ml`, and must be validated on
     hobbyist-density boards before it's trusted (domain-shift risk).

## Decisions (as agreed)

- **Curated parts bin, checked into the repo**, grown over time: real `.kicad_mod`
  footprint files + a `parts.json` index (LCSC #, value, package, Basic/Extended,
  footprint filename). Ferrite reads the `.kicad_mod` and embeds it — same S-expr
  format as the board, so the existing parser does the lifting.
- **Netlist format is JSON** (`board.json`), schema-validated:
  - `board`: `{ width_mm, height_mm, layers: 2|4 }`
  - `parts`: `[{ ref, bin, at?, lock? }]` — parts without `at` are auto-placed; parts
    with `at` + `lock` (connectors, edge pins, mounting holes) stay put.
  - `nets`: `[{ name, pads: ["REF.pad", ...] }]`
- **Skip the schematic for v1.**
- **Training data: `bshada/open-schematics` only** (87.9k rows, `pcb_files` column holds
  raw `.kicad_pcb` strings; 6.7GB Parquet; CC-BY-4.0). PCBWorld dropped.

## Subcommand Surface

| Command | Role |
| --- | --- |
| `ferrite new --design board.json --bin parts/ --out board.kicad_pcb` | netlist + bin → board |
| `ferrite place --in board.kicad_pcb [--lock ...] [--warm-start] [--no-ml] [--seed]` | SA placement |
| `ferrite route --in board.kicad_pcb [--layers 2\|4] [--incremental] [--net NAME] [--no-ml]` | routing |
| `ferrite gate --in board.kicad_pcb` | kicad-cli DRC, pass/fail JSON |
| `ferrite export --in board.kicad_pcb --out fab/` | gerbers + drill + BOM + CPL |
| `ferrite parts search <query>` / `parts refresh` / `parts stock <lcsc>` | offline JLCPCB parts |
| `ferrite skills install [--target] [--global\|--local] [--yes]` | install SKILL.md |

All workflow commands emit structured JSON to stdout (or via `--json`).

## Module Layout (deviation from the user's SPEC.md)

- `GRID_SIZE = 256` everywhere (rasterizer, `ml.rs`, trainer).
- **New `src/compile.rs`** — `ferrite new`: expand netlist + bin into a `.kicad_pcb`
  (footprint instantiation, pad-net binding, net table, Edge.Cuts outline, mounting
  holes) and emit a human-reviewable `docs/NETLIST.md` connectivity table.
- **New `src/parts.rs`** — `ferrite parts`: load/search the Basic+Preferred CSV (or
  in-stock SQLite), optional live per-part stock check.
- **New `src/export.rs`** — `ferrite export`: wrap `kicad-cli pcb export
  gerbers/drill/bom/pos` into JLCPCB's expected file layout.
- ML framing in `src/ml.rs` renamed to "density prior"; `hotspot_score` unchanged.
- Router bar softened: recovery hooks are the honest output; "0 DRC" is the target for
  *the user's* boards, not arbitrary boards.

## SKILL.md Workflow (embedded) — stage-gated, Copperhead-style

The embedded `SKILL.md` drives an eight-stage pipeline (modeled on Copperhead). Each
stage produces an artifact on disk, verifies its gate, commits, then **stops and
presents the artifact for human review** before the next stage starts. One commit per
stage. ⬛ marks a copper border — the gate is a KiCad/ferrite verification, not just
"the file exists."

| # | Stage | Artifact | Gate |
| --- | --- | --- | --- |
| in | brief | `brief.md` | the user's own words |
| 01 | spec | `docs/SPEC.md` | budgets section with concrete numbers |
| 02 | architecture | `docs/SUBSYSTEMS.md` | written rationale under every subsystem |
| 03 | parts | `docs/BOM.md` | every part: LCSC # justified against a datasheet, in the bin, Basic/Extended + stock noted |
| 04 | netlist | `design/board.json` + `docs/NETLIST.md` | `ferrite new` compiles clean; human reviews the generated table |
| 05 | layout | `design/board.kicad_pcb` | `ferrite place` + `ferrite route`, then `ferrite gate` reports 0 DRC errors and 0 unconnected nets ⬛ |
| 06 | outputs | `fab/` gerbers / drill / BOM / CPL | files on disk |
| 07 | firmware | `firmware/pins.h` | pin assignments match the netlist |
| 08 | dev plan | `docs/DEVPLAN.md` | written bring-up + test plan |

Stage rules encoded in the skill:

- A stage commits only once its artifact is on disk and its gate passes; the process
  **pauses for human review/approval** before the next stage begins.
- Stages 01–03 are pure documents — `ferrite` never runs before stage 04.
- Stages 04–06 are geometry: the agent calls `ferrite new` / `place` / `route` / `gate`
  / `export`; it never hand-edits the board S-expr.
- Stage 05 recovery: on unrouted nets, use the reported `(X,Y)` bottlenecks (incremental
  reroute, `--warm-start` nudge, pin swap) — not manual trace edits.
- `DECISIONS.md` + `CHANGELOG.md` are appended to at each stage (drift prevention).

Standing rules: never invent a part not in the bin; never invent a part number it
cannot justify from a datasheet; never hand-edit the board S-expr.

## Revised Milestones

- **M1 — Foundation & compile:** parser/writer, `compile.rs` (`new` → board +
  `docs/NETLIST.md`), parts bin + `parts.rs`, `skills.rs` + SKILL.md, `export-dataset` +
  rasterizer, training script.
  Accept: `ferrite new` produces a valid board + NETLIST.md from a sample netlist;
  `export-dataset` converts open-schematics boards to `.npz` without panics.
- **M2 — ML inference:** `ml.rs` loads the embedded ONNX (256 grid), matches PyTorch
  output within 1e-4 in <15ms.
- **M3 — Placer:** `place` reaches 0 courtyard overlap / 0 edge overflow with locked
  anchors; `--warm-start` nudges passives locally.
- **M4 — Router, gate, export:** `route` + recovery hooks; `gate` passes on a 2-layer
  test board; `export` produces JLCPCB-ready files.

## Left to the Builder

- Exact `board.json` schema + validation; pad-name normalization between netlist and
  `.kicad_mod`.
- SA schedule constants, router cost weights, and the ML `alpha` blending.
- Default design rules (track/clearance/via sizes, pad-halo), overridable in the design
  file. Start hobbyist-safe (0.2mm track/clearance).
- JLCPCB BOM/CPL column conventions and CPL rotation handling.
- Mounting holes as a bin entry type.

## Future ML Roadmap

Once the v1 density-prior is embedded and validated, the same `tract-onnx` pipeline
(shared rasterizer, 256 grid, `ml.rs` loader) is the substrate for additional
lightweight ONNX models. All of them reuse the netlist + parts-bin architecture.

| Model / Extension | Target | Input → Output | Expected Impact |
| --- | --- | --- | --- |
| 1. Multi-layer & directional density U-Net | `place`, `route` | `(C, 256, 256)` → `(L, 256, 256)` per-layer + H/V maps | separates `F.Cu`/`B.Cu`/inner layers so A\* picks layer transitions (vias) instead of wide detours |
| 2. Netlist GNN placer | `place` | netlist hypergraph (parts, pins, nets) → initial `(x, y, rot)` clusters | captures logical hierarchy (buck loop, MCU + decoupling caps) that 2D grids miss; warm-start before SA legalization |
| 3. Neural A\* cost-to-go | `route` | active net endpoints + density map → `(256, 256)` residual cost-to-go | replaces optimistic octilinear distance around U-shaped blockages; 5–10× fewer A\* expansions |
| 4. Learned net-ordering & rip-up policy | `route` | per-net features (wirelength, pin count, overlap) → priority/rip-up score | schedules high-contention nets first; prevents early channel lockout |
| 5. Surrogate DRC & parasitic risk | `gate`, `route` | local routed patch `(C, 64, 64)` → spacing/acid-trap/crosstalk score | pre-filters layouts in microseconds before a full `kicad-cli` DRC |

Iteration order (unchanged from the original spec):

1. **Multi-layer U-Net** — easiest: same pipeline, more target channels.
2. **Net-ordering scorer** — highest routing-completion gain; log rip-up/blocked nets during `route`.
3. **GNN placement initializer** — largest placement-quality leap; `export-dataset` emits netlist edge lists.

Note: because ferrite owns the netlist (stage 04), models 2 and 4 consume an
already-parsed graph — no extra parsing needed.
