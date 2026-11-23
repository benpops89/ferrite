# Routing Recovery and Benchmark Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make ferrite's router lose fewer nets on real boards, measured against a committed benchmark.

**Architecture:** Seven tasks. First make the router explain its failures and add a reproducible suite with a baseline; then fix the mechanisms the census exposes: layer-aware pad blocking, rotated pad rectangles, plane-net names, and a bounded rip-up/retry pass. Every behaviour change is gated on the same suite.

**Tech Stack:** Rust 2021, `serde`/`serde_json`, `clap`, existing `ferrite` board model and router; `kicad-cli` for DRC.

**Spec:** `docs/superpowers/specs/2026-11-23-routing-recovery-design.md`

## Global Constraints

- No new crates. Use `serde`, `serde_json`, `rand_chacha`, and `std` only.
- Router output must stay deterministic: the same board and options produce byte-identical routed files across runs.
- No ML training, no placer changes, no ONNX contract changes. The density prior stays opt-in and unembedded.
- Suite boards live in gitignored `sinter/boards/`; a missing board is a hard error naming the file and the fetch instruction, never a silent skip.
- Runtime comparisons run single-threaded on the same machine. p90 must stay ≤ 1.5× the recorded baseline.
- Grid stays 0.1 mm, track 0.2 mm, clearance 0.2 mm. Two-layer default.
- `cargo test --release` and `cargo clippy --all-targets` must be clean before each commit.
- Commit after every task with the message given in its last step.

## Review Focus

- A pad listing `*.Cu` on a two-layer board must block both layers; an SMD `F.Cu` pad must block only `F.Cu`. (Task 4)
- A manifest referencing a missing or unreadable board must fail with the path and fetch instruction, not skip. (Task 2)
- A board with zero routable nets must report fully routed and zero wirelength without panicking or dividing by zero. (Task 2)
- A zero retry budget or an expired per-board timeout must return the copper routed so far, set `timed_out` when the clock expired, and never hang. (Task 6)
- `--incremental` must never rip or rewrite copper that existed before the call. (Task 6)

## File Structure

- Modify `ferrite/src/router.rs` — search telemetry, pad layer/rect helpers, plane names, retry loop.
- Create `ferrite/src/suite.rs` — manifest, suite runner, summary, baseline comparison.
- Modify `ferrite/src/lib.rs` — export `suite`, dispatch, `cmd_route_suite`.
- Modify `ferrite/src/cli.rs` — `RouteSuite` subcommand.
- Modify `ferrite/tests/router.rs` — telemetry, pad layer, plane, retry tests.
- Create `ferrite/tests/suite.rs` — manifest, runner, summary, comparison tests.
- Create `ferrite/tests/cli_route_suite.rs` — CLI smoke test.
- Create `eval/routing/quick.json`, `eval/routing/full.json` — manifests.
- Generate `eval/routing/baseline-quick-2026-11-23.json`, `eval/routing/baseline-full-2026-11-23.json`.
- Create `docs/superpowers/specs/2026-11-23-routing-recovery-results.md` at the end.

---

### Task 1: Search telemetry

**Files:**
- Modify: `ferrite/src/router.rs`
- Test: `ferrite/tests/router.rs`

**Interfaces:**
- Consumes: existing `route(&mut Board, &RouteOptions, Option<&dyn DensityModel>) -> Result<RouteReport>`.
- Produces:
  - `pub enum FailureKind { StartBlocked, GoalBlocked, Exhausted }` with `pub fn label(self) -> &'static str` and `#[serde(rename_all = "kebab-case")]`, serialising as `start-blocked`, `goal-blocked`, `exhausted`.
  - `pub struct NetAttempt { pub net: String, pub order: usize, pub routed: bool, pub failure: Option<FailureKind>, pub expanded: usize, pub closest_h: f64 }`.
  - `RouteReport.attempts: Vec<NetAttempt>`.
  - `UnroutedNet.failure: FailureKind` and `UnroutedNet.closest_h: f64`.
  - Internal `struct Search { path: Option<Path>, expanded: usize, closest_h: f64, closest_cell: (i32, i32) }`; `Grid::astar(...) -> Result<Search>`.

- [ ] **Step 1: Write the failing telemetry tests**

Add to `ferrite/tests/router.rs`. Add the import `use ferrite::router::{route, FailureKind, Layers, RouteOptions};` and a helper that returns eight 0.3 mm-wide segments forming a 1.6 mm square around a point, on each given layer, for net 2:

```rust
#[test]
fn blocked_goal_reports_goal_blocked() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    b.segments.extend(ring_around((32.0, 20.0), 2, &["F.Cu", "B.Cu"]));
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 0);
    assert_eq!(report.unrouted[0].failure, FailureKind::GoalBlocked);
    let a = report.attempts.iter().find(|a| a.net == "SIG").unwrap();
    assert_eq!(a.failure, Some(FailureKind::GoalBlocked));
    assert!(a.expanded > 0);
}

#[test]
fn blocked_start_reports_start_blocked() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    b.segments.extend(ring_around((8.0, 10.0), 2, &["F.Cu", "B.Cu"]));
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 0);
    assert_eq!(report.unrouted[0].failure, FailureKind::StartBlocked);
}
```

Extend the existing `reports_a_bottleneck_when_fully_blocked` with:

```rust
let a = report.attempts.iter().find(|a| a.net == "SIG").unwrap();
assert_eq!(a.failure, Some(FailureKind::Exhausted));
assert!(a.closest_h > 0.0);
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --release --test router blocked_`
Expected: compile error — `FailureKind`, `attempts`, `failure`, `ring_around` do not exist.

- [ ] **Step 3: Implement telemetry in `ferrite/src/router.rs`**

Add the derives so the suite can serialise attempts:
`#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]` on `FailureKind`, and `#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]` on `NetAttempt`.

Change `Grid::astar` to return `Search`: count popped states in `expanded`, track the minimum `self.heuristic(cell, goal_cell)` over popped states in `closest_h` and the cell that produced it in `closest_cell`, and return `Search { path: Some(...), .. }` on success. On exhaustion return `Search { path: None, .. }`.

Add two private helpers:

```rust
/// True when every neighbour of `cell` is blocked on every routed layer.
fn ring_blocked(grid: &Grid, blocked: &HashSet<(i32, i32, u8)>, cell: (i32, i32), layers: &[&str]) -> bool
fn classify_failure(grid: &Grid, blocked: &HashSet<(i32, i32, u8)>, start: (i32, i32), goal: (i32, i32), layers: &[&str], search: &Search) -> FailureKind
```

`ring_blocked` checks the eight neighbours plus the cell itself; a neighbour outside the grid counts as blocked. `classify_failure` returns `StartBlocked` if the start ring is blocked, then `GoalBlocked` if the goal ring is blocked, otherwise `Exhausted`.

In `route()`, push one `NetAttempt` per routed or failed net in routing order. On failure set `UnroutedNet.failure` and `.closest_h` from the classification and search. Keep `closest_reach` for `bottleneck`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cd ferrite && cargo test --release --test router`
Expected: all router tests pass, including the three telemetry assertions.

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/router.rs ferrite/tests/router.rs
git commit -m "feat(router): report per-net failure telemetry"
```

---

### Task 2: Suite library

**Files:**
- Create: `ferrite/src/suite.rs`
- Modify: `ferrite/src/lib.rs` (add `pub mod suite;` beside the other modules)
- Test: `ferrite/tests/suite.rs`

**Interfaces:**
- Consumes: `router::{route, Layers, RouteOptions, NetAttempt}`, `ml::load_model`, `pcb::{sexp, model}`.
- Produces:
  - `pub struct Manifest { pub version: u32, pub board_root: PathBuf, pub boards: Vec<ManifestBoard> }`, `pub struct ManifestBoard { pub name: String, pub class: String, pub notes: Option<String> }`, both `serde::{Serialize, Deserialize}`.
  - `pub struct SuiteOptions { pub layers: Layers, pub no_ml: bool, pub timeout_ms: u64, pub retry_budget_ms: u64, pub commit: String, pub command: String }`.
  - `pub struct SuiteReport { pub header: Header, pub boards: Vec<BoardResult>, pub summary: Summary }` (Serialize + Deserialize).
  - `pub struct Header { pub commit: String, pub version: String, pub manifest: String, pub manifest_path: String, pub timeout_ms: u64, pub retry_budget_ms: u64, pub grid_mm: f64, pub track_mm: f64, pub clearance_mm: f64, pub command: String }`.
  - `pub struct BoardResult { pub name: String, pub class: String, pub fully_routed: bool, pub routed: usize, pub unrouted_nets: Vec<String>, pub wirelength_mm: f64, pub vias: usize, pub plane_vias: usize, pub runtime_ms: u64, pub timed_out: bool, pub passes: usize, pub rips: usize, pub attempts: Vec<NetAttempt> }`.
  - `pub struct Summary { pub boards: usize, pub fully_routed: usize, pub partial: usize, pub timed_out: usize, pub unrouted_nets: usize, pub wirelength_mm: f64, pub runtime_median_ms: u64, pub runtime_p90_ms: u64, pub runtime_max_ms: u64, pub by_class: BTreeMap<String, ClassSummary> }`, `pub struct ClassSummary { pub boards: usize, pub fully_routed: usize, pub unrouted_nets: usize }`.
  - `pub fn load_manifest(path: &Path) -> Result<Manifest>`; `board_root` resolves relative to the manifest file's parent.
  - `pub fn summarise(boards: &[BoardResult]) -> Summary`.
  - `pub fn run(manifest_path: &Path, opts: &SuiteOptions) -> Result<SuiteReport>`.
  - `pub fn compare(current: &SuiteReport, baseline: &SuiteReport) -> Vec<String>`.

- [ ] **Step 1: Write the failing suite tests**

Create `ferrite/tests/suite.rs`:

```rust
use ferrite::suite::{compare, run, summarise, BoardResult, SuiteOptions};
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn write_manifest(dir: &Path, root: &Path, names: &[&str]) -> PathBuf {
    // writes (version/board_root/boards) JSON; root is absolute in these tests
}

#[test]
fn zero_net_board_counts_as_fully_routed() {
    let b = BoardResult { name: "empty".into(), class: "sparse".into(), fully_routed: true,
        routed: 0, unrouted_nets: vec![], wirelength_mm: 0.0, vias: 0, plane_vias: 0,
        runtime_ms: 1, timed_out: false, passes: 1, rips: 0, attempts: vec![] };
    let s = summarise(&[b]);
    assert_eq!(s.boards, 1);
    assert_eq!(s.fully_routed, 1);
    assert_eq!(s.partial, 0);
    assert_eq!(s.unrouted_nets, 0);
}

#[test]
fn runs_manifest_boards_in_order() {
    let dir = tempdir("order");
    let m = write_manifest(&dir, &fixtures(), &["led.kicad_pcb", "boards/routed.kicad_pcb"]);
    let opts = SuiteOptions { layers: ferrite::router::Layers::Two, no_ml: true,
        timeout_ms: 120_000, retry_budget_ms: 0, commit: "test".into(), command: "test".into() };
    let r = run(&m, &opts).unwrap();
    assert_eq!(r.boards.len(), 2);
    assert_eq!(r.boards[0].name, "led.kicad_pcb");
    assert_eq!(r.boards[1].name, "boards/routed.kicad_pcb");
    assert_eq!(r.summary.boards, 2);
    assert_eq!(r.header.manifest, "manifest.json");
}

#[test]
fn missing_board_fails_loudly() {
    let dir = tempdir("missing");
    let m = write_manifest(&dir, &fixtures(), &["does-not-exist.kicad_pcb"]);
    let opts = /* same as above */;
    let err = run(&m, &opts).unwrap_err().to_string();
    assert!(err.contains("does-not-exist.kicad_pcb"));
    assert!(err.to_lowercase().contains("fetch"));
}

#[test]
fn compare_flags_regressions_and_runtime() {
    // build two reports with identical header.manifest; baseline has
    // board_a fully_routed, current has board_a partial and p90 2x
    // assert violations mentions "board_a" and "p90"
}
```

Add a `fn tempdir(tag: &str) -> PathBuf` using `std::env::temp_dir().join(format!("ferrite-suite-{tag}-{}", std::process::id()))` with `create_dir_all`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --release --test suite`
Expected: compile error — module `suite` does not exist.

- [ ] **Step 3: Implement `ferrite/src/suite.rs`**

`load_manifest` reads JSON, checks `version == 1`, rejects duplicate board names, and resolves `board_root` against `manifest_path.parent()`.

`run` loads the manifest, loads the model once via `ml::load_model(opts.no_ml)` (pass `model.as_ref().map(|m| m as &dyn DensityModel)` to `route`), and for each board in manifest order. A board name without a `.kicad_pcb` extension gets one appended; `BoardResult.name` is the manifest name verbatim.

1. Read the `.kicad_pcb` file. On failure return `Error::msg(format!("cannot read {path}: {e}; fetch boards with sinter/src/fetch_boards.py and put them under sinter/boards/"))`.
2. Parse with `sexp::parse` then `model::parse_board`; a parse error is a hard error naming the board.
3. Time `route(&mut board, &opts, model)` with `std::time::Instant`; `RouteOptions` sets `layers`, `no_ml`, and `..Default::default()` for now (Task 6 forwards the budgets).
4. Build `BoardResult`: `fully_routed = report.unrouted.is_empty()`, `unrouted_nets` from report order, `runtime_ms`, `passes`/`rips` from the report (both 0 until Task 6), and `timed_out: false` (Task 6 wires the real flag).
5. `header.manifest` is the manifest file name, `header.manifest_path` its display path, `header.version` `env!("CARGO_PKG_VERSION")`, constants from `router::{GRID_MM, TRACK_MM, CLEARANCE_MM}`.

`summarise` computes medians on a sorted copy of runtimes (even count: lower middle, integer) and p90 as the element at `ceil(0.9 * n) - 1`. `fully_routed + partial == boards`. `by_class` is a `BTreeMap` for deterministic order.

`compare` returns strings; violations: manifest name mismatch; any baseline `fully_routed` board that is not fully routed now; any baseline board with `timed_out == false` that is `timed_out` now; `summary.unrouted_nets` greater than baseline; p90 greater than `1.5 * baseline p90` (when baseline p90 is nonzero). Runtime violations name both values.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cd ferrite && cargo test --release --test suite`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/suite.rs ferrite/src/lib.rs ferrite/tests/suite.rs
git commit -m "feat(suite): add routing benchmark library"
```

---

### Task 3: `route-suite` CLI, manifests, baseline

**Files:**
- Modify: `ferrite/src/cli.rs`, `ferrite/src/lib.rs`
- Create: `ferrite/tests/cli_route_suite.rs`, `eval/routing/quick.json`, `eval/routing/full.json`
- Generate: `eval/routing/baseline-quick-2026-11-23.json`, `eval/routing/baseline-full-2026-11-23.json`

**Interfaces:**
- Consumes: Task 2's `suite::{run, compare, load_manifest, SuiteOptions, SuiteReport}`.
- Produces: CLI `ferrite route-suite --manifest PATH [--baseline PATH] [--out PATH] [--layers two|four] [--no-ml] [--timeout-ms N] [--route-budget-ms N]`.

- [ ] **Step 1: Write the failing CLI test**

Create `ferrite/tests/cli_route_suite.rs`:

```rust
#[test]
fn route_suite_writes_json_and_compares_against_itself() {
    let dir = std::env::temp_dir().join(format!("ferrite-suite-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("manifest.json");
    let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    std::fs::write(&manifest, serde_json::json!({
        "version": 1,
        "board_root": fixtures.to_str().unwrap(),
        "boards": [{"name": "led.kicad_pcb", "class": "typical"}]
    }).to_string()).unwrap();

    let first = dir.join("first.json");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["route-suite", "--manifest", manifest.to_str().unwrap(),
               "--out", first.to_str().unwrap(), "--no-ml", "--json"])
        .output().unwrap();
    assert!(first.exists(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    let second = dir.join("second.json");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["route-suite", "--manifest", manifest.to_str().unwrap(),
               "--baseline", first.to_str().unwrap(),
               "--out", second.to_str().unwrap(), "--no-ml", "--json"])
        .output().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["summary"]["boards"], 1);
    assert_eq!(report["header"]["retry_budget_ms"], 30000);
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cd ferrite && cargo test --release --test cli_route_suite`
Expected: the subcommand is unrecognised.

- [ ] **Step 3: Implement the CLI**

Add to `Command` in `cli.rs`:

```rust
RouteSuite {
    #[arg(long)] manifest: PathBuf,
    #[arg(long)] baseline: Option<PathBuf>,
    #[arg(long)] out: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = Layers::Two)] layers: Layers,
    #[arg(long)] no_ml: bool,
    #[arg(long, default_value_t = 120_000)] timeout_ms: u64,
    #[arg(long, default_value_t = 30_000)] route_budget_ms: u64,
}
```

In `dispatch`, map it to `cmd_route_suite(...)`. In `lib.rs`:

- `fn cmd_route_suite(...) -> Result<()>`: `commit` = output of `git rev-parse --short HEAD` (trimmed; `"unknown"` on failure); `command` = `std::env::args().collect::<Vec<_>>().join(" ")`.
- Run the suite, write pretty JSON to `--out` when given, print the same JSON to stdout when `--json`, otherwise a one-line summary.
- If `--baseline` is given, read it with `serde_json::from_str::<SuiteReport>`, call `compare`, print each violation to stderr, and `std::process::exit(1)` when non-empty. For every board present in both reports, also print its wirelength delta to stderr (reported, not gated).

- [ ] **Step 4: Create the manifests**

`eval/routing/quick.json` (12 boards):

```json
{
  "version": 1,
  "board_root": "../../sinter/boards",
  "boards": [
    {"name": "board_011_000", "class": "sparse", "notes": "2 nets"},
    {"name": "board_050_000", "class": "sparse", "notes": "1 net"},
    {"name": "board_052_000", "class": "sparse", "notes": "2 nets"},
    {"name": "board_028_000", "class": "sparse", "notes": "4 nets"},
    {"name": "board_000_000", "class": "typical", "notes": "19 nets, 1.5 s"},
    {"name": "board_012_000", "class": "typical", "notes": "36 nets, 1.1 s"},
    {"name": "board_024_000", "class": "typical", "notes": "27 nets, 5.2 s"},
    {"name": "board_091_000", "class": "typical", "notes": "28 nets, 3.7 s"},
    {"name": "board_095_000", "class": "known-partial", "notes": "14 unrouted"},
    {"name": "board_044_000", "class": "known-partial", "notes": "7 unrouted"},
    {"name": "board_007_000", "class": "known-partial", "notes": "1 unrouted"},
    {"name": "board_085_000", "class": "known-partial", "notes": "1 unrouted"}
  ]
}
```

`eval/routing/full.json` (30 boards): the 12 `known-partial` boards `007, 027, 037, 041, 042, 044, 057, 058, 066, 067, 085, 095`; the 4 slowest non-partial boards `062, 038, 064, 016` as `known-slow`; the 8 `sparse` boards `011, 050, 052, 028, 018, 029, 045, 070`; and `typical` boards `000, 012, 024, 091, 025, 061`. Copy the notes convention from `quick.json`.

- [ ] **Step 5: Generate and commit the baselines**

Run from the repo root, on unmodified routing behaviour:

```bash
cd ferrite
cargo run --release -- route-suite --manifest ../eval/routing/quick.json \
  --out ../eval/routing/baseline-quick-2026-11-23.json --no-ml \
  --timeout-ms 120000 --route-budget-ms 60000 --json > /dev/null
cargo run --release -- route-suite --manifest ../eval/routing/full.json \
  --out ../eval/routing/baseline-full-2026-11-23.json --no-ml \
  --timeout-ms 120000 --route-budget-ms 60000 --json > /dev/null
```

Expected: both files exist and their `header.commit` equals `git rev-parse --short HEAD`; the quick suite finishes under 90 s. If a board file is missing, stop and fetch the boards — do not edit the manifest to skip it.

- [ ] **Step 6: Run the tests and commit**

Run: `cd ferrite && cargo test --release --test cli_route_suite`
Expected: PASS.

```bash
git add ferrite/src/cli.rs ferrite/src/lib.rs ferrite/tests/cli_route_suite.rs eval/routing
git commit -m "feat: add route-suite CLI and baseline"
```

---

### Task 4: Layer-aware pad blocking and rotated pad rectangles

**Files:**
- Modify: `ferrite/src/router.rs`
- Test: `ferrite/tests/router.rs`

**Interfaces:**
- Consumes: `pcb::model::{Pad, Rect}`.
- Produces:
  - `pub fn pad_layer_indices(pad: &Pad, layers: &[&str]) -> Vec<u8>`.
  - `pub fn pad_rect(pad: &Pad, footprint_rot: f64) -> Rect`.
  - `Grid::paint_rect` / `unpaint_rect` gain a `layers: &[u8]` parameter.

- [ ] **Step 1: Write the failing pure and routing tests**

Add to `ferrite/tests/router.rs`:

```rust
#[test]
fn pad_layers_map_to_routed_layers() {
    use ferrite::router::pad_layer_indices;
    let layers = ["F.Cu", "B.Cu"];
    assert_eq!(pad_layer_indices(&pad_with_layers("1", 1, &["F.Cu"]), &layers), vec![0]);
    assert_eq!(pad_layer_indices(&pad_with_layers("1", 1, &["*.Cu"]), &layers), vec![0, 1]);
    assert_eq!(pad_layer_indices(&pad_with_layers("1", 1, &["F.Mask"]), &layers), vec![0, 1]);
    assert_eq!(pad_layer_indices(&pad_with_layers("1", 1, &[]), &layers), vec![0, 1]);
}

#[test]
fn pad_rect_swaps_at_ninety_degrees() {
    use ferrite::router::pad_rect;
    let p = pad_with_size("1", 1, (10.0, 10.0), (6.0, 0.5), &["F.Cu"]);
    let r = pad_rect(&p, 90.0);
    assert!((r.w - 0.5).abs() < 1e-9 && (r.h - 6.0).abs() < 1e-9);
    assert!((r.x - 9.75).abs() < 1e-9 && (r.y - 7.0).abs() < 1e-9);
}

#[test]
fn smd_pad_blocks_only_its_own_layer() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    b.footprints.push(Footprint {
        reference: "U1".into(), at: (20.0, 15.0), rot: 0.0,
        pads: vec![pad_with_size("1", 2, (20.0, 15.0), (40.0, 12.0), &["F.Cu"])],
        courtyard: None,
    });
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 1, "{report:?}");
    assert!(b.segments.iter().any(|s| s.layer == "B.Cu"), "must use B.Cu under the SMD pad");
}

#[test]
fn through_hole_pad_blocks_every_layer() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    b.footprints.push(Footprint {
        reference: "J9".into(), at: (20.0, 15.0), rot: 0.0,
        pads: vec![pad_with_size("1", 2, (20.0, 15.0), (40.0, 12.0), &["*.Cu"])],
        courtyard: None,
    });
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 0, "{report:?}");
}
```

Add helpers `pad_with_layers`, `pad_with_size` beside the existing `pad()`.

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --release --test router pad_`
Expected: compile error — `pad_layer_indices` / `pad_rect` missing.

- [ ] **Step 3: Implement the helpers and use them**

`pad_layer_indices`: start from an empty `Vec<u8>`. If `pad.layers` is empty, or contains no entry equal to `*.Cu` and no entry ending in `.Cu`, return `(0..layers.len())`. `*.Cu` returns all indices. Otherwise push the index of each `pad.layers` entry found in `layers`. Return indices in ascending order, deduplicated.

`pad_rect`: centre `(pad.pos)`, size `(pad.size.0, pad.size.1)`; if `((rot.rem_euclid(360.0) / 90.0).round() as i64) % 2 != 0` swap the size; return `Rect { x: pos.0 - w/2, y: pos.1 - h/2, w, h }`.

Change `paint_rect`/`unpaint_rect` to loop over the passed layer indices instead of `0..4`. Update call sites:
- segment painting: `&[layer_index as u8]`
- pad painting and same-net unpainting: `&pad_layer_indices(pad, layers)` with `pad_rect(pad, fp.rot)` instead of the manual rect.

Do not change `raster.rs`.

- [ ] **Step 4: Run the tests and the suite gate**

Run: `cd ferrite && cargo test --release --test router`
Expected: PASS.

Run: `cd ferrite && cargo run --release -- route-suite --manifest ../eval/routing/quick.json --baseline ../eval/routing/baseline-quick-2026-11-23.json --no-ml --timeout-ms 120000 --route-budget-ms 60000 --json`
Expected: exit 0, no violations, and `summary.unrouted_nets` ≤ baseline.

If DRC fails on the A/B boards (`ferrite new` + `place --no-ml --seed 7` + `route` + `gate`), restrict unblocking to pads with explicit `F.Cu`/`B.Cu` entries and keep `*.Cu` conservative, then rerun.

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/router.rs ferrite/tests/router.rs
git commit -m "fix(router): block pads only on their copper layers"
```

---

### Task 5: Plane-net classification

**Files:**
- Modify: `ferrite/src/router.rs`
- Test: `ferrite/src/router.rs` (in-file `#[cfg(test)] mod tests`), `ferrite/tests/router.rs`

**Interfaces:**
- Produces: private `fn is_plane_net(name: &str) -> bool`; behaviour only.

- [ ] **Step 1: Write the failing classification test**

Add at the end of `ferrite/src/router.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::is_plane_net;

    #[test]
    fn plane_names_are_normalised() {
        for name in ["GND", "gnd", "GNDIO", "DGND", "+5V", "+3V3", "VCC", "VBAT"] {
            assert!(is_plane_net(name), "{name} must be a plane");
        }
        for name in ["12V_PROT", "UART_TX", "Net-(D1-K)", ""] {
            assert!(!is_plane_net(name), "{name} must not be a plane");
        }
    }
}
```

Add to `ferrite/tests/router.rs`:

```rust
#[test]
fn plus_5v_is_fanned_out_on_four_layers() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "+5V".into() });
    b.footprints[0].pads.push(pad("2", 2, (8.0, 12.0)));
    b.footprints[1].pads.push(pad("2", 2, (32.0, 22.0)));
    let mut o = opts();
    o.layers = Layers::Four;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.plane_vias, 2, "{report:?}");
    assert_eq!(report.routed, 1);
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --release plane`
Expected: `+5V` and `GNDIO` assertions fail.

- [ ] **Step 3: Implement normalisation**

Replace `is_plane_net`:

```rust
fn is_plane_net(name: &str) -> bool {
    let n = name.trim().trim_start_matches('+').to_ascii_uppercase();
    matches!(n.as_str(), "GND" | "GNDA" | "AGND" | "DGND" | "GNDIO" | "GND_DET")
        || n.starts_with("3V3") || n.starts_with("5V")
        || n.starts_with("VCC") || n.starts_with("VDD")
        || n.starts_with("VBAT") || n.starts_with("VBUS")
}
```

- [ ] **Step 4: Run the tests and the suite gate**

Run: `cd ferrite && cargo test --release`
Expected: PASS.

Run the quick suite with `--layers two` and again with `--layers four` against the quick baseline (two-layer baseline is the gate; the four-layer run is recorded, not gated).
Expected: two-layer run exit 0.

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/router.rs ferrite/tests/router.rs
git commit -m "fix(router): recognise common plane net names"
```

---

### Task 6: Bounded rip-up and retry

**Files:**
- Modify: `ferrite/src/router.rs`, `ferrite/src/suite.rs`
- Test: `ferrite/tests/router.rs`, `ferrite/tests/suite.rs`

**Interfaces:**
- Produces:
  - `RouteOptions` gains `pub max_passes: usize`, `pub timeout_ms: u64`, `pub retry_budget_ms: u64`, `pub rip_radius_mm: f64`, `pub congestion_weight: f64`; `Default` sets `3`, `120_000`, `30_000`, `1.5`, `0.5`.
  - `RouteReport` gains `pub passes: usize`, `pub rips: usize`, `pub pass_unrouted: Vec<usize>`, `pub timed_out: bool`.
  - `suite::run` forwards `timeout_ms` and `retry_budget_ms` into `RouteOptions` and sets `BoardResult.timed_out` from the report.

- [ ] **Step 1: Refactor the single pass without changing behaviour**

Extract the net loop into:

```rust
struct PassResult { routed: Vec<(String, i32, Vec<Segment>, Vec<Via>, f64)>, failed: Vec<(String, i32, (f64, f64), (i32, i32), FailureKind, f64)>, attempts: Vec<NetAttempt> }
fn route_pass(board: &mut Board, grid: &Grid, blocked: &HashSet<(i32, i32, u8)>, layers: &[&str], opts: &RouteOptions, heat: Option<&[f32]>, penalty: Option<&[f32]>, net_filter: Option<&HashSet<i32>>) -> Result<PassResult>
```

The `failed` tuple is `(net, net_id, bottleneck_mm, closest_cell, kind, closest_h)` so the retry loop can rip around the search's actual closest-reachable cell. Also add `RouteReport.pass_unrouted: Vec<usize>` and push `report.unrouted.len()` after each pass.

Keep `route()` calling it once and committing the result. All existing tests must pass unchanged: `cd ferrite && cargo test --release --test router`.

- [ ] **Step 2: Write the failing recovery and budget tests**

Add to `ferrite/tests/router.rs` a fixture builder and tests:

```rust
/// F.Cu-only corridor board: B.Cu is blanketed, a wall at x=20 has a 3 mm gap
/// at y=15 and a second gap at y=28. NET_A runs (8,15)-(32,15); NET_B runs
/// (20,8)-(20,22) and can only cross through the y=15 gap.
fn corridor_board() -> Board { /* build per comment; wall segments net 9, both layers */ }

#[test]
fn retry_recovers_a_net_lost_to_greedy_order() {
    let mut b = corridor_board();
    let report = route(&mut b, &opts(), None).unwrap();
    assert!(report.passes >= 2, "{report:?}");
    assert!(report.rips >= 1, "{report:?}");
    assert_eq!(report.unrouted.len(), 0, "{report:?}");
    assert!(b.segments.iter().any(|s| s.net_id == 1));
    assert!(b.segments.iter().any(|s| s.net_id == 2));
}

#[test]
fn zero_retry_budget_keeps_first_pass_result() {
    let mut b = corridor_board();
    let mut o = opts();
    o.retry_budget_ms = 0;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.passes, 1);
    assert_eq!(report.rips, 0);
    assert_eq!(report.unrouted.len(), 1);
    assert!(!report.timed_out);
}

#[test]
fn timeout_returns_best_known_copper() {
    let mut b = corridor_board();
    let mut o = opts();
    o.timeout_ms = 0;
    let report = route(&mut b, &o, None).unwrap();
    assert!(report.timed_out);
    assert!(!report.unrouted.is_empty());
    assert!(!b.segments.is_empty(), "copper routed before the deadline is kept");
}

#[test]
fn retry_is_deterministic_and_never_rips_pre_existing_copper() {
    let mut a = corridor_board();
    let mut o = opts();
    o.incremental = true;
    let pre: Vec<Segment> = a.segments.clone();
    let before = pre.len();
    let r1 = route(&mut a, &o, None).unwrap();
    let mut c = corridor_board();
    let r2 = route(&mut c, &o, None).unwrap();
    assert_eq!(a.segments[..before], pre[..], "pre-existing copper must be unchanged");
    assert_eq!(r1.passes, r2.passes);
    assert_eq!(r1.rips, r2.rips);
    assert_eq!(a.segments, c.segments);
    assert!(a.segments.iter().all(|s| s.net_id != 9), "foreign copper untouched");
}
```

Define the `corridor_board` geometry exactly as in the comment: 40×30 mm outline, board `layers: 2`, nets 0/1/2/9 named `""`, `NET_A`, `NET_B`, `WALL`; `NET_A` pads at (8,15) and (32,15); `NET_B` pads at (20,8) and (20,22); wall segments on `F.Cu` and `B.Cu` from (20,0) to (20,13.5) and (20,16.5) to (20,26); and a `B.Cu` blanket of horizontal segments for net 9 at every 0.5 mm from y=0 to y=30 spanning x=0..40. Net ordering ties break by name, so `NET_A` routes before `NET_B`.

- [ ] **Step 3: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --release --test router retry_`
Expected: compile error — new `RouteOptions`/`RouteReport` fields and `passes` missing.

- [ ] **Step 4: Implement the retry loop**

In `route()`:

1. Record `orig_segments = board.segments.len()` and `orig_vias = board.vias.len()` immediately after the plane fanout. Only the tail ranges `[orig_segments..]` and `[orig_vias..]` are rip-able.
2. Track `usage: Vec<f32>` of length `grid.w * grid.h * 4`; set `1.0` for every cell of every committed path.
3. First pass with `penalty: None`. Commit. `passes = 1`.
4. While `unrouted` is non-empty, `passes < opts.max_passes`, `retry_budget_ms > 0`, and elapsed < `timeout_ms`:
   - Sort unrouted by (ascending count of free start-ring cells, descending pin count, name). The free count is the number of the 8 neighbours that are unblocked on at least one routed layer, using the current `blocked` set.
   - Pick the first and take its `closest_cell` from the pass result as the rip centre.
   - Collect rip net ids from tail segments/vias whose distance to the centre ≤ `rip_radius_mm`; if none, all net ids in the tail.
   - Remove those nets' tail segments/vias (`drain` + filter), increment `rips` by the number of nets ripped.
   - Route the failed net alone through the freed cells (`net_filter` of one id).
   - Re-route each ripped net with `penalty: Some(&usage)` and `congestion_weight` added to A* step cost.
   - Keep the new state only if `unrouted.len()` decreased; otherwise restore the previous board and stop.
   - Recompute `usage` from the final paths.
5. The clock checks happen between nets and between passes; the current A* call always finishes. Set `timed_out` when `elapsed >= timeout_ms` stopped work.
6. `astar` gains `penalty: Option<&[f32]>`; step cost adds `opts_penalty * penalty[idx]` where `idx = ((y * grid.w + x) * 4 + layer)`. Keep the heat term unchanged.
7. Forward `retry_budget_ms`/`timeout_ms` in `suite::run` and set `timed_out`.

Determinism: no `HashMap` iteration may decide rips or ordering; sort rip ids before routing.

- [ ] **Step 5: Run the tests, the suite gate, and clippy**

Run: `cd ferrite && cargo test --release --test router`
Expected: PASS, including the four new tests.

Run: `cd ferrite && cargo run --release -- route-suite --manifest ../eval/routing/quick.json --baseline ../eval/routing/baseline-quick-2026-11-23.json --no-ml --timeout-ms 120000 --route-budget-ms 60000 --json`
Expected: exit 0, no board regression, `summary.unrouted_nets` ≤ baseline.

Run: `cd ferrite && cargo clippy --all-targets -- -D warnings`
Expected: clean.

- [ ] **Step 6: Commit**

```bash
git add ferrite/src/router.rs ferrite/src/suite.rs ferrite/tests/router.rs ferrite/tests/suite.rs
git commit -m "feat(router): bounded rip-up and retry"
```

---

### Task 7: Census, promotion gate, results

**Files:**
- Create: `docs/superpowers/specs/2026-11-23-routing-recovery-results.md`, `eval/routing/after-full-2026-11-23.json`
- Modify: `docs/superpowers/specs/2026-11-23-routing-recovery-design.md` (status only)

- [ ] **Step 1: Run the full gate**

```bash
cd ferrite
cargo test --release
cargo clippy --all-targets -- -D warnings
cargo run --release -- route-suite --manifest ../eval/routing/full.json \
  --baseline ../eval/routing/baseline-full-2026-11-23.json --no-ml \
  --timeout-ms 120000 --route-budget-ms 60000 --json \
  > ../eval/routing/after-full-2026-11-23.json
```

Expected: tests and clippy clean; suite exits 0 with no violations; full suite under 12 minutes. If a board regressed, stop and fix before writing results.

- [ ] **Step 2: Run the sparse A/B**

```bash
mkdir -p /tmp/ab
cd ferrite
for b in board-12 board-6; do
  cargo run --release -- new --design ../eval/ab/$b.json --bin parts --out /tmp/ab/$b.kicad_pcb
  cargo run --release -- place --in /tmp/ab/$b.kicad_pcb --out /tmp/ab/$b-placed.kicad_pcb \
    --no-ml --seed 7 --json > /tmp/ab/$b-place.json
  cargo run --release -- route --in /tmp/ab/$b-placed.kicad_pcb \
    --out /tmp/ab/$b-routed.kicad_pcb --no-ml --json > /tmp/ab/$b-route.json
  cargo run --release -- gate --in /tmp/ab/$b-routed.kicad_pcb --json
done
```

Expected: both boards route 10/10 and 5/5, and `gate` passes. Record HPWL, wirelength, vias, and the gate result.

- [ ] **Step 3: Write the results doc**

Group the failure census from the after-run with an inline command, for example:

```bash
python - <<'EOF'
import json, collections
r = json.load(open('eval/routing/after-full-2026-11-23.json'))
c = collections.Counter(a['failure'] for b in r['boards'] for a in b['attempts'] if a['failure'])
print(dict(c))
EOF
```

Include: baseline vs after tables (quick and full) with fully-routed boards, unrouted nets, wirelength, median/p90/max runtime; the failure census by kind; the A/B table; the DRC result; and a verdict. State plainly whether the design's targets (≤16 unrouted nets, ≥75/81 fully routed, p90 ≤1.5×) were met. If not, keep the work on its branch and say what remains.

- [ ] **Step 4: Update the design status and commit**

Change the design doc's `Status: awaiting approval` to `Status: implemented` and add a link to the results doc.

```bash
git add docs/superpowers/specs/2026-11-23-routing-recovery-results.md \
  docs/superpowers/specs/2026-11-23-routing-recovery-design.md \
  eval/routing/after-full-2026-11-23.json
git commit -m "docs: record routing recovery results"
```

---

## Self-Review Notes

- Spec coverage: telemetry §2 → Task 1; suite/baseline §1, §6 → Tasks 2–3 (Task 3 also generates `after-full` in Task 7); layer-aware pads and rotation §3 → Task 4; plane names §4 → Task 5; rip-up §5 → Task 6; census/decision §7 → Task 7.
- Type consistency: `NetAttempt`/`FailureKind` defined in Task 1 are the only attempt types used by `suite.rs`; `pad_layer_indices` and `pad_rect` are the names used by both the router and its tests; `SuiteReport` is the type both the CLI and `--baseline` read.
- Review Focus coverage: `*.Cu` → Task 4; missing board → Task 2; zero-net summary → Task 2; timeout/zero budget → Task 6; incremental → Task 6.

---

## Execution amendments (2026-11-23)

The plan's task order held, but implementation exposed three prerequisites that
became their own tasks before retry:

- **Task 5b:** cross-net blocking. Copper routed earlier in the call was not in
  the obstacle set, so different nets shorted. `Grid::paint_path` now paints
  committed paths into the running set; `crossing_nets_do_not_short` pins it.
- **Task 5c:** re-baseline. The first baselines were produced by the shorting
  router and were discarded.
- **Task 5d/5e:** edge-inset pads (clamp + stub) and `search_cap` (5M, because
  successful corpus searches need up to 3.9M). Both changed outcomes, so the
  baselines were regenerated again.

Task 6 shipped with two rulings: rip at most the two nearest nets (four or more
cost runtime without recovering nets), and prove recovery on the corpus rather
than with a brittle synthetic fixture. Results are in
`docs/superpowers/specs/2026-11-23-routing-recovery-results.md`: full suite
17→18 fully routed, 54→53 unrouted, p90 49.6→48.4 s; the design's absolute
targets were void and the gate is now relative to the corrected baseline.
