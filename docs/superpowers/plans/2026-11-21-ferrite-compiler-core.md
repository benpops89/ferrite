# ferrite Compiler Core Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the deterministic core of `ferrite` — netlist + parts-bin → board, placement, routing, DRC gate, and JLCPCB export — runnable end-to-end with `--no-ml`.

**Architecture:** A lossless S-expression tree (`sexp.rs`) is the source of truth for reading/writing `.kicad_pcb`; a structured `Board` view is derived from it for geometry. `compile.rs` expands the JSON netlist + curated bin into a board tree. Placer and router mutate the tree surgically; gate and export shell out to `kicad-cli`.

**Tech Stack:** Rust 1.100 (edition 2021), clap (derive), serde/serde_json, ndarray (+npy/npz), rand/rand_chacha, anyhow. No ML yet — `ml.rs` only defines a `DensityModel` trait and a no-op impl (tract-onnx lands in the ML plan).

**Spec:** `docs/superpowers/specs/2026-11-21-ferrite-design.md`

## Global Constraints

- Rust 1.100 via `mise`; edition 2021; no nightly; `cargo test --release` and `cargo build --release` are canonical.
- Crate name and binary name are both `ferrite`. Workspace is side-by-side: the Rust crate lives at `ferrite/` and the Python project at `sinter/`, both under the repo root. In this plan, Rust crate paths (`Cargo.toml`, `src/`, `tests/`, `parts/`, `skills/`, `assets/`) are relative to the `ferrite/` crate root; `.gitignore` is at the repo root.
- All coordinates and sizes are `f64` millimeters. No integer pixel math outside `raster.rs`.
- `GRID_SIZE = 256` (single constant in `raster.rs`).
- Surgical writing: a round-trip never reformats the file; only the targeted `(at ...)`, `(segment ...)`, `(via ...)` nodes change. Untouched regions stay byte-identical.
- Workflow subcommands print a human summary by default and a JSON report to stdout when `--json` is passed.
- Default design rules (builder-settable later): track width 0.2mm, clearance 0.2mm, via 0.3mm/0.2mm, power via 0.4mm/0.2mm.
- No runtime Python or external `.so`; `kicad-cli` (native or Flatpak) is the only external process.

## Review Focus

The five input classes most likely to bite a user that no task's normal tests exercise:

1. Truncated or malformed `.kicad_pcb` → parser returns a contextual error, never panics. *(pinned in Task 2)*
2. Netlist references a pad that doesn't exist on the bin footprint → `ferrite new` fails loudly naming `REF.pad`. *(Task 7)*
3. Board with no `Edge.Cuts` outline → rasterizer and placer error, never emit a garbage grid. *(Task 8)*
4. Extreme aspect-ratio board → rasterizer preserves aspect ratio (no stretching). *(Task 8)*
5. `kicad-cli` missing or only available via Flatpak → `gate`/`export` return an actionable error, not a panic. *(Tasks 13, 14)*

---

### Task 1: Cargo scaffold + CLI skeleton

**Files:**
- Create: `Cargo.toml`
- Create: `src/main.rs`
- Create: `src/lib.rs`
- Create: `src/error.rs`
- Create: `.gitignore`

**Interfaces:**
- Produces: `ferrite::Error` (anyhow-style), `ferrite::run() -> Result<()>`, and a clap `Cli` with subcommands `new place route gate export parts skills export-dataset` (all stubbed to `unimplemented!("...")` except `--help`/`--version`).

- [ ] **Step 1: Write the failing test**

```rust
// tests/cli.rs
#[test]
fn version_and_help_work() {
    assert!(std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .arg("--version").output().unwrap().status.success());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test cli`
Expected: FAIL (binary doesn't exist).

- [ ] **Step 3: Implement `Cargo.toml`, `src/main.rs`, `src/lib.rs`, `src/error.rs`**

Dependencies in `Cargo.toml`: `clap = { version = "4", features = ["derive"] }`, `anyhow`, `serde = { version = "1", features = ["derive"] }`, `serde_json`, `ndarray = "0.15"`, `ndarray-npy = "0.8"`, `rand`, `rand_chacha`, `dialoguer`, `dirs`. A `#[derive(Parser)]` CLI with the seven subcommands, each carrying its documented flags, plus a global `--json`. `run()` dispatches to stubs.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --test cli`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml src/ .gitignore tests/cli.rs
git commit -m "feat: scaffold ferrite CLI and crate skeleton"
```

### Task 2: S-expression parser

**Files:**
- Create: `src/pcb/sexp.rs`
- Create: `src/pcb/mod.rs` (empty `pub mod sexp;`)
- Test: `src/pcb/sexp.rs` `#[cfg(test)]` + `tests/sexp.rs`

**Interfaces:**
- Produces:
```rust
pub enum Node { Atom(String), List(Vec<Node>) }
pub fn parse(input: &str) -> Result<Vec<Node>>;          // top-level forms
pub fn to_string(forms: &[Node]) -> String;               // canonical, quoted where needed
pub fn find<'a>(form: &'a Node, key: &str) -> Option<&'a Node>;   // first (key ...) child
pub fn find_all<'a>(form: &'a Node, key: &str) -> Vec<&'a Node>;
pub fn atom(form: &Node) -> Option<&str>;                 // Atom text
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn parses_nested_and_quoted() {
    let forms = parse(r#"(net 1 "GND") (gr_line (start 0 0) (end 1 1))"#).unwrap();
    assert_eq!(forms.len(), 2);
    assert_eq!(atom(find(&forms[0], "net").unwrap()), Some("1"));
    // round-trip preserves atoms and structure
    assert_eq!(parse(&to_string(&forms)).unwrap().len(), 2);
}
#[test]
fn truncated_input_errors_not_panics() {
    assert!(parse("(net 1 \"GND\"").is_err());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test parse`
Expected: FAIL (module missing).

- [ ] **Step 3: Implement `sexp.rs`**

A hand-rolled recursive-descent tokenizer/parser. Tokens: `(`, `)`, quoted strings (with `\"` and `\\` escapes), and bare atoms (any run of non-whitespace/non-paren). Preserve original atom spelling. Error carries a byte offset and a message.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test parse`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/pcb/
git commit -m "feat: add lossless S-expression parser"
```

### Task 3: Board model + parser

**Files:**
- Create: `src/pcb/model.rs`
- Modify: `src/pcb/mod.rs`
- Create: `tests/fixtures/led.kicad_pcb` (minimal board: 1 net, 1 footprint, 1 segment, 1 via, Edge.Cuts rect)

**Interfaces:**
- Produces:
```rust
pub struct Rect { pub x: f64, pub y: f64, pub w: f64, pub h: f64 }
pub struct Pad { pub number: String, pub net_id: i32, pub pos: (f64, f64), pub size: (f64, f64), pub layers: Vec<String> }
pub struct Footprint { pub reference: String, pub at: (f64, f64), pub rot: f64, pub pads: Vec<Pad>, pub courtyard: Option<Rect> }
pub struct Net { pub id: i32, pub name: String }
pub struct Segment { pub start: (f64, f64), pub end: (f64, f64), pub width: f64, pub layer: String, pub net_id: i32 }
pub struct Via { pub at: (f64, f64), pub size: f64, pub drill: f64, pub net_id: i32 }
pub struct Board { pub outline: Option<Rect>, pub nets: Vec<Net>, pub footprints: Vec<Footprint>, pub segments: Vec<Segment>, pub vias: Vec<Via> }
pub fn parse_board(forms: &[Node]) -> Result<Board>;
pub fn net_name(board: &Board, id: i32) -> Option<&str>;
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn parses_led_fixture() {
    let text = std::fs::read_to_string("tests/fixtures/led.kicad_pcb").unwrap();
    let board = parse_board(&sexp::parse(&text).unwrap()).unwrap();
    assert_eq!(board.footprints.len(), 1);
    assert_eq!(board.footprints[0].reference, "D1");
    assert_eq!(board.segments.len(), 1);
    assert!(board.outline.is_some());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test parses_led_fixture`
Expected: FAIL (module missing).

- [ ] **Step 3: Implement `model.rs`**

Walk the parsed tree: `(kicad_pcb ...)` → `(footprint ...)`, `(net N "name")`, `(segment ...)`, `(via ...)`, and `Edge.Cuts` `gr_*` primitives → bounding `Rect`. Read `(at X Y [rot])` (default rot 0). Read pads under each footprint with their `(net N "name")` and layer list. `net_id` uses the `N` int; `net_name` maps back.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test parses_led_fixture`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/pcb/ tests/fixtures/led.kicad_pcb
git commit -m "feat: parse kicad_pcb into Board model"
```

### Task 4: Surgical writer

**Files:**
- Create: `src/pcb/write.rs`
- Test: `tests/write.rs`

**Interfaces:**
- Produces (all operate on the lossless tree, preserving formatting):
```rust
pub fn set_footprint_at(forms: &mut [Node], reference: &str, x: f64, y: f64, rot: f64) -> Result<()>;
pub fn append_segment(forms: &mut [Node], seg: &Segment) -> Result<()>;
pub fn append_via(forms: &mut [Node], via: &Via) -> Result<()>;
pub fn strip_routing(forms: &mut [Node]) -> usize;   // remove all (segment|via) on signal layers, return count
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn placement_edit_is_surgical() {
    let text = std::fs::read_to_string("tests/fixtures/led.kicad_pcb").unwrap();
    let mut forms = sexp::parse(&text).unwrap();
    set_footprint_at(&mut forms, "D1", 10.0, 20.0, 90.0).unwrap();
    let out = sexp::to_string(&forms);
    assert!(out.contains("(at 10 20 90)"));
    // everything outside the D1 footprint is byte-identical
}
#[test]
fn strip_routing_removes_only_signal_segments() {
    // strip, then assert segment count == 0 and via count == 0, footprints untouched
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test write`
Expected: FAIL.

- [ ] **Step 3: Implement `write.rs`**

`set_footprint_at` finds the `(footprint (reference "X") ...)` form and replaces its `(at ...)` child (or inserts one). `append_segment`/`append_via` insert `(segment ...)`/`(via ...)` forms into the top-level list before the closing paren. `strip_routing` removes those forms. No other text is touched.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test write`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/pcb/write.rs tests/write.rs
git commit -m "feat: surgical board writer (at/segment/via edits)"
```

### Task 5: Curated parts-bin loader

**Files:**
- Create: `src/parts_bin.rs`
- Create: `tests/fixtures/bin/parts.json` + `tests/fixtures/bin/footprints/res_0402.kicad_mod` + `led_0603.kicad_mod` (tiny synthetic footprints)
- Test: `tests/parts_bin.rs`

**Interfaces:**
- Produces:
```rust
pub struct BinPart { pub name: String, pub lcsc: String, pub value: String, pub package: String, pub basic: bool, pub footprint: Node }  // footprint = parsed .kicad_mod
pub struct PartsBin { parts: HashMap<String, BinPart> }
pub fn load_bin(dir: &Path) -> Result<PartsBin>;          // reads parts.json + referenced .kicad_mod
pub fn footprint_for<'a>(bin: &'a PartsBin, name: &str) -> Option<&'a Node>;
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn loads_bin_and_footprints() {
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    let p = footprint_for(&bin, "res-0402").unwrap();
    assert_eq!(atom(find(p, "footprint").unwrap()).is_some(), true); // .kicad_mod root is (module ...)
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test parts_bin`
Expected: FAIL.

- [ ] **Step 3: Implement `parts_bin.rs`**

`parts.json` schema: `{ "parts": [ { "name", "lcsc", "value", "package", "basic", "footprint": "footprints/res_0402.kicad_mod" } ] }`. Load each `.kicad_mod` through `sexp::parse` and store the root `(module ...)` node. Error if a referenced footprint file is missing or unparseable.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test parts_bin`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/parts_bin.rs tests/fixtures/bin tests/parts_bin.rs
git commit -m "feat: load curated parts bin (.kicad_mod + parts.json)"
```

### Task 6: Netlist design schema + validation

**Files:**
- Create: `src/design.rs`
- Test: `tests/design.rs`

**Interfaces:**
- Produces (serde structs mirroring the spec):
```rust
#[derive(Deserialize)] pub struct Design { pub board: BoardSpec, pub parts: Vec<PartSpec>, pub nets: Vec<NetSpec> }
#[derive(Deserialize)] pub struct BoardSpec { pub width_mm: f64, pub height_mm: f64, pub layers: u8 }
#[derive(Deserialize)] pub struct PartSpec { pub r#ref: String, pub bin: String, pub at: Option<(f64, f64)>, pub lock: Option<bool> }
#[derive(Deserialize)] pub struct NetSpec { pub name: String, pub pads: Vec<String> }
pub fn load_design(path: &Path) -> Result<Design>;
pub fn validate(design: &Design, bin: &PartsBin) -> Result<()>;  // every ref unique, every bin exists, every REF.pad resolves
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn rejects_unknown_ref_pad() {
    let d = load_design(Path::new("tests/fixtures/design-bad-pad.json")).unwrap();
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    let err = validate(&d, &bin).unwrap_err().to_string();
    assert!(err.contains("D1.99"));           // names the exact offending pad
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test design`
Expected: FAIL.

- [ ] **Step 3: Implement `design.rs`**

Serde structs + `load_design` (serde_json) + `validate`. `validate` checks: unique refs; each `bin` exists in `PartsBin`; each `REF.pad` string splits on the *first* `.` into `(ref, pad_number)` and the pad number exists on that footprint; net names non-empty; board dims positive; `layers` is 2 or 4.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test design`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/design.rs tests/design.rs tests/fixtures/design-bad-pad.json
git commit -m "feat: netlist design schema and validation"
```

### Task 7: `ferrite new` (netlist + bin → board + NETLIST.md)

**Files:**
- Create: `src/compile.rs`
- Modify: `src/main.rs` (wire `new` subcommand)
- Test: `tests/new.rs` + fixture `tests/fixtures/design-ok.json`

**Interfaces:**
- Consumes: `Design`, `PartsBin`, `sexp::{Node, parse, to_string}`
- Produces:
```rust
pub fn compile(design: &Design, bin: &PartsBin) -> Result<CompiledBoard>;
pub struct CompiledBoard { pub board_text: String, pub netlist_md: String }
```
`board_text` is a full `.kicad_pcb` (version 20240108 or later) with the net table, all footprints instantiated (unplaced parts at origin, `at`+`lock` parts placed), pads bound to nets, `Edge.Cuts` rect of `width_mm`×`height_mm`, and mounting-hole parts placed. `netlist_md` is a markdown table: `| Ref | Pad | Net |`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn compiles_valid_design() {
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    let d = load_design(Path::new("tests/fixtures/design-ok.json")).unwrap();
    validate(&d, &bin).unwrap();
    let out = compile(&d, &bin).unwrap();
    let board = parse_board(&sexp::parse(&out.board_text).unwrap()).unwrap();
    assert_eq!(board.footprints.len(), d.parts.len());
    assert_eq!(board.nets.len(), d.nets.len());
    assert!(board.outline.is_some());
    assert!(out.netlist_md.contains("| D1 | 1 |"));
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test compiles_valid_design`
Expected: FAIL.

- [ ] **Step 3: Implement `compile.rs`**

Assemble the tree: header `(kicad_pcb (version ...) (generator "ferrite"))`; net table `(net 0 "")`, `(net 1 "GND")`, …; for each part, splice the bin's `(module ...)` node into a `(footprint ...)` wrapper with `(reference ...)`, `(at ...)`, and rewritten pad `(net N "...")` children; `(gr_rect ...)` on `Edge.Cuts` for the outline. Serialize via `sexp::to_string`. Build `netlist_md` from the resolved pads. Reject on `validate` failure.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test compiles_valid_design`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/compile.rs src/main.rs tests/new.rs tests/fixtures/design-ok.json
git commit -m "feat: compile netlist + bin into kicad_pcb and NETLIST.md"
```

### Task 8: Rasterizer

**Files:**
- Create: `src/raster.rs`
- Test: `tests/raster.rs`

**Interfaces:**
- Produces:
```rust
pub const GRID_SIZE: usize = 256;
pub fn board_to_input(board: &Board) -> Result<Array3<f32>>;    // (3, 256, 256) in [0,1]
pub fn board_to_target(board: &Board) -> Result<Array3<f32>>;   // (1, 256, 256) in [0,1]
pub fn mapping(board: &Board) -> Result<(f64 /*scale*/, (f64, f64) /*offset*/)>;  // mm -> px
```
Channel 0 = pads/obstacles; channel 1 = ratsnest density (exclude GND/power planes on 4-layer); channel 2 = keepout/edge. `mapping` scales uniformly so the longest edge fits in 240px, centered. Error if `outline` is `None`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn pad_pixel_is_one() {
    let board = /* synthetic board: outline 100x100mm, one pad at center */;
    let x = board_to_input(&board).unwrap();
    assert_eq!(x.shape(), &[3, 256, 256]);
    assert_eq!(x[[0, 128, 128]], 1.0);   // pad at center
    assert_eq!(x[[2, 0, 0]], 1.0);       // corner is keepout (outside edge)
}
#[test]
fn no_outline_errors() {
    assert!(board_to_input(&Board::default()).is_err());
}
#[test]
fn preserves_aspect_ratio() {
    // 10x40mm board: the 10mm axis maps to fewer px than the 40mm axis
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test raster`
Expected: FAIL.

- [ ] **Step 3: Implement `raster.rs`**

Rasterize pads (channel 0) and the ratsnest bounding boxes/MST edges (channel 1, +0.1 clamped), and mark keepout (channel 2) via point-in-outline. `board_to_target` accumulates segment/via pixels (density, clamped). Use `ndarray` with the mapping from `mapping()`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test raster`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/raster.rs tests/raster.rs
git commit -m "feat: 256-grid board rasterizer"
```

### Task 9: `ferrite export-dataset`

**Files:**
- Create: `src/dataset.rs`
- Modify: `src/main.rs`
- Test: `tests/dataset.rs`

**Interfaces:**
- Consumes: `parse_board`, `board_to_input`, `board_to_target`, quality filters.
- Produces: `pub fn export_dataset(in_dir: &Path, out_dir: &Path, layers: LayerCount) -> Result<DatasetReport>`; `DatasetReport { boards: usize, skipped: usize, skipped_reasons: BTreeMap<String, usize> }`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn exports_npz_with_right_shapes() {
    export_dataset(Path::new("tests/fixtures/boards"), Path::new(&tmp), LayerCount::Any).unwrap();
    // read back via ndarray-npy npz: x.shape() == [3,256,256], y.shape() == [1,256,256]
}
#[test]
fn skips_unrouted_board() {
    // fixture with <20 segments -> skipped, report lists reason
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test dataset`
Expected: FAIL.

- [ ] **Step 3: Implement `dataset.rs`**

Walk `in_dir` recursively for `*.kicad_pcb`; apply the spec's quality filters (≥20 segments, valid Edge.Cuts, aspect ratio ≤4); rasterize; write `<name>.npz` (`x`, `y`) via `ndarray_npy::WriteNpzError`/npz writer; tally skips by reason.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test dataset`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/dataset.rs src/main.rs tests/dataset.rs
git commit -m "feat: export-dataset to .npz tensors"
```

### Task 10: DensityModel trait + no-op model

**Files:**
- Create: `src/ml.rs`
- Test: `tests/ml.rs`

**Interfaces:**
- Produces:
```rust
pub trait DensityModel: Send + Sync {
    fn predict(&self, grid: &[f32]) -> Result<Vec<f32>>;       // 256*256 heatmap
}
pub struct NoopModel;
impl DensityModel for NoopModel { /* returns all zeros */ }
pub fn hotspot_score(heat: &[f32], threshold: f32) -> f32;     // sum(max(0, v - threshold))
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn hotspot_scores_above_threshold_only() {
    assert_eq!(hotspot_score(&[0.9, 0.5, 0.8], 0.7), 0.3); // 0.2 + 0.0 + 0.1
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test ml`
Expected: FAIL.

- [ ] **Step 3: Implement `ml.rs`**

Trait + no-op + `hotspot_score`. (tract-onnx implementation arrives in the ML plan; placer/router only ever hold `Option<&dyn DensityModel>`.)

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test ml`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/ml.rs tests/ml.rs
git commit -m "feat: DensityModel trait and no-op model"
```

### Task 11: Simulated-annealing placer + `place` CLI

**Files:**
- Create: `src/placer.rs`
- Modify: `src/main.rs`
- Test: `tests/placer.rs` + fixture `tests/fixtures/two-overlapping.kicad_pcb`

**Interfaces:**
- Consumes: `Board`, `set_footprint_at`, `Option<&dyn DensityModel>`.
- Produces:
```rust
pub struct PlaceOptions { pub lock: Vec<String>, pub lock_existing: bool, pub warm_start: bool, pub seed: u64, pub no_ml: bool }
pub struct PlaceReport { pub overlaps: usize, pub edge_overflows: usize, pub hpwl_mm: f64, pub hotspot: f32 }
pub fn anneal(board: &mut Board, opts: &PlaceOptions, model: Option<&dyn DensityModel>) -> Result<PlaceReport>;
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn removes_overlap_keeps_lock() {
    let mut b = /* two footprints overlapping, one locked */;
    let rep = anneal(&mut b, &PlaceOptions{ lock: vec!["J1".into()], ..Default::default() }, None).unwrap();
    assert_eq!(rep.overlaps, 0);
    assert_eq!(rep.edge_overflows, 0);
    assert_eq!(b.footprints[locked_idx].at, original_at);  // unchanged
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test placer`
Expected: FAIL.

- [ ] **Step 3: Implement `placer.rs`**

Move operators (70% translate scaled to temperature, 20% rotate 90°, 10% swap), cost = HPWL + `w_ov(T)`·overlap + `w_edge`·edge-overflow + `w_ml`·hotspot (refreshed every 25 steps in the cooler half, only if a model is present). Locked footprints (via `--lock`, mounting holes, `lock_existing`) are immutable but counted in HPWL/overlap. Snap to 0.1mm grid and verify zero courtyard overlap + zero edge overflow before writing via `set_footprint_at`. `--warm-start` sets `T_init = 5.0` and a small move radius; else `T_init = 100.0`. Seed via `rand_chacha`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test placer`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/placer.rs src/main.rs tests/placer.rs tests/fixtures/two-overlapping.kicad_pcb
git commit -m "feat: simulated-annealing placer with locked anchors"
```

### Task 12: ML-guided router + `route` CLI

**Files:**
- Create: `src/router.rs`
- Modify: `src/main.rs`
- Test: `tests/router.rs`

**Interfaces:**
- Consumes: `Board`, `append_segment`, `append_via`, `strip_routing`, `Option<&dyn DensityModel>`.
- Produces:
```rust
pub struct RouteOptions { pub layers: LayerCount, pub incremental: bool, pub only_net: Option<String>, pub no_ml: bool }
pub struct UnroutedNet { pub net: String, pub bottleneck: (f64, f64) }
pub struct RouteReport { pub routed: usize, pub unrouted: Vec<UnroutedNet>, pub vias: usize, pub wirelength_mm: f64 }
pub fn route(board: &mut Board, opts: &RouteOptions, model: Option<&dyn DensityModel>) -> Result<RouteReport>;
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn routes_two_pin_net_directly() {
    // board with two pads on the same net, empty interior
    let rep = route(&mut b, &RouteOptions{ layers: LayerCount::Two, ..Default::default() }, None).unwrap();
    assert_eq!(rep.routed, 1);
    assert_eq!(rep.unrouted.len(), 0);
    assert_eq!(b.segments.len(), 1);
}
#[test]
fn reports_bottleneck_when_blocked() {
    // pad completely walled off by locked obstacle -> routed==0, unrouted[0].bottleneck set
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test router`
Expected: FAIL.

- [ ] **Step 3: Implement `router.rs`**

0.05mm occupancy grid inflated by `(track_width/2 + clearance)`; octilinear A* with cardinal=1.0, diagonal=1.414, bend=0.2, via=20.0, plus `alpha * heatmap[p]` when a model is present. 3+ pin nets: MST decomposition, previously-routed same-net cells cost 0 (Steiner T-junctions); no stub-tapping on 2-pin nets. Negotiated rip-up/reroute (≤15 iters) until no overlaps. Collapse staircase paths to octilinear `(segment ...)`/`(via ...)` primitives via line-of-sight. On failure, emit `(X,Y)` bottleneck cell. `--layers 4`: first fan out GND (`In1.Cu`) and 3V3 (`In2.Cu`) pads with 0.4/0.2mm vias and exclude those nets from signal routing. `--incremental`/`--net` route only the requested nets on top of existing copper.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test router`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/router.rs src/main.rs tests/router.rs
git commit -m "feat: octilinear pathfinder router with recovery hooks"
```

### Task 13: `ferrite gate` (DRC)

**Files:**
- Create: `src/gate.rs`
- Modify: `src/main.rs`
- Test: `tests/gate.rs`

**Interfaces:**
- Produces:
```rust
pub struct GateReport { pub unconnected: usize, pub drc_errors: usize, pub shorting: usize, pub clearance: usize, pub pass: bool }
pub fn run_drc(board: &Path) -> Result<GateReport>;
pub fn find_kicad_cli() -> Result<Command>;   // native first, then flatpak
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn parses_drc_json() {
    // use a fixture kicad-cli JSON with 1 unconnected item -> pass == false, unconnected == 1
}
#[test]
fn missing_kicad_cli_is_actionable() {
    // with PATH stripped, find_kicad_cli() errors with a message mentioning kicad-cli/flatpak
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test gate`
Expected: FAIL.

- [ ] **Step 3: Implement `gate.rs`**

`find_kicad_cli` probes `/usr/bin/kicad-cli` then `flatpak run --command=kicad-cli org.kicad.KiCad`. Run `kicad-cli pcb drc --format json -o out.json board.kicad_pcb`; parse `unconnected_items`, `drc_errors`, `shorting_items`, `clearance_violations`; `pass = unconnected==0 && drc_errors==0`. Exit non-zero on fail.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test gate`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/gate.rs src/main.rs tests/gate.rs
git commit -m "feat: kicad-cli DRC gate"
```

### Task 14: `ferrite export` (JLCPCB fab files)

**Files:**
- Create: `src/export.rs`
- Modify: `src/main.rs`
- Test: `tests/export.rs`

**Interfaces:**
- Produces:
```rust
pub struct ExportReport { pub files: Vec<PathBuf> }
pub fn export(board: &Path, out_dir: &Path) -> Result<ExportReport>;
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn exports_expected_file_set() {
    // with a fake kicad-cli shim on PATH that touches the expected files, assert files == gerbers/drill/BOM/CPL
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test export`
Expected: FAIL.

- [ ] **Step 3: Implement `export.rs`**

Wrap `kicad-cli pcb export gerbers/drill/bom/pos` into `out_dir/` with JLCPCB's expected layout (gerber files, `*.drl`, `BOM.csv`, `CPL.csv`). Reuse `find_kicad_cli` from `gate.rs`. Report the list of produced files.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test export`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/export.rs src/main.rs tests/export.rs
git commit -m "feat: JLCPCB fab export (gerbers/drill/BOM/CPL)"
```

### Task 15: End-to-end smoke test

**Files:**
- Modify: `tests/e2e.rs`

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn netlist_to_fab_smoke() {
    // new -> place -> route -> gate: assert the board parses, DRC report produced,
    // place/route reports have zero overlaps and routed>0; export skipped if kicad-cli absent.
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test e2e`
Expected: FAIL.

- [ ] **Step 3: Implement the end-to-end driver**

Compose the library calls for a 2-layer fixture design with a locked USB-C connector: `compile` → `anneal` → `route` → `run_drc`. Assert each stage's report invariants hold and the final board re-parses.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --test e2e`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add tests/e2e.rs
git commit -m "test: end-to-end netlist-to-DRC smoke"
```
