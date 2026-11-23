# Manufacturable Boards (Milestone 1: Correctness) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make ferrite's output manufacturable — `kicad-cli` opens ferrite boards and reports zero shorts / zero clearance violations on the macropad stand-in (board-12).

**Architecture:** Fix the board writer so embedded footprints lose library-only nodes (`compile.rs`); raise via geometry to KiCad minimums and correct the clearance model's per-obstacle inflation (`router.rs`); wire `kicad-cli pcb drc` into `route-suite --gate` so every run is scored against KiCad (`suite.rs`, `cli.rs`, `lib.rs`); then validate end-to-end.

**Tech Stack:** Rust (workspace crate `ferrite/`), KiCad 10.0.8 `/usr/bin/kicad-cli`, `tract-onnx` (unchanged, `--no-ml` still works).

**Spec:** `docs/superpowers/specs/2026-11-23-manufacturable-boards-design.md`

## Global Constraints

- KiCad **10.0.8** at `/usr/bin/kicad-cli` is the DRC authority; never reimplement clearance in ferrite.
- Router constants stay `GRID_MM = 0.1`, `TRACK_MM = 0.2`, `CLEARANCE_MM = 0.2`; only the *inflation* and *via* geometry change.
- Via geometry must be **≥ 0.5 mm diameter / 0.3 mm drill** (both `VIA_*` and `PLANE_VIA_*`).
- ML prior untouched; `--no-ml` must keep working; ONNX contract unchanged.
- Tests that shell out to kicad-cli must **skip** (not fail) when `/usr/bin/kicad-cli` is absent: `if ferrite::gate::find_kicad_cli().is_err() { eprintln!("skipping: no kicad-cli"); return; }`.
- New `#[serde(default)]` fields on serialized structs, so the existing `eval/routing/*.json` baselines still deserialize.
- Cargo target dir is the **workspace root**; run test commands from `ferrite/` (e.g. `cargo test --release writer_sanitize`).
- Implement in a git worktree (create it with superpowers:using-git-worktrees at execution time), not on `main`.
- No git remote; merging is local.

## Review Focus

The five failure modes most likely to bite, that no task's happy-path test exercises:

1. **A compiled board still carries a library-only node** (a future `(tstamp …)`, or `(attr …)` misuse) and kicad-cli silently refuses to open it. → Task 1's load test asserts `gate::run_drc` returns `Ok` on a compiled board; Task 1's structural test pins the three known node kinds.
2. **kicad-cli missing in a clean environment** turns the gate into a hard test failure. → Task 4 and Task 5 tests skip when `find_kicad_cli()` errs.
3. **Clearance inflation too aggressive** blocks everything (completion collapses to zero) while DRC passes. → Task 3 pins exact inflation values (0.4 / 0.3); Task 5's acceptance test still routes board-12 and reports unrouted, so a total blockage is visible.
4. **Via minimums raised but the plane-fanout path still emits the old sizes.** → Task 2's test pins all four `VIA_*`/`PLANE_VIA_*` constants.
5. **`route-suite --gate` writes a board kicad-cli can't re-open** (round-trip drops a required node) and every board errors. → Task 4's CLI test runs `--gate` on a real fixture board (`led.kicad_pcb`) and asserts a successful exit with a `drc` field present.

---

### Task 1: Writer sanitization — strip footprint-only nodes

**Files:**
- Modify: `ferrite/src/compile.rs` — the `instantiate()` loop `for node in footprint.iter().skip(2)`.
- Test: `ferrite/tests/writer_sanitize.rs` (new).

**Interfaces:**
- Consumes: `compile::compile(&Design, &PartsBin) -> Result<CompiledBoard>` (unchanged), `pcb::sexp::{parse, Node}`, `gate::{find_kicad_cli, run_drc}`.
- Produces: compiled `.kicad_pcb` text whose `(footprint …)` children never include `version`, `generator`, or `generator_version`.

- [ ] **Step 1: Write the failing tests** in `ferrite/tests/writer_sanitize.rs`

```rust
use ferrite::pcb::sexp::{self, Node};

fn compile_ok() -> ferrite::compile::CompiledBoard {
    let bin = ferrite::parts_bin::load_bin(std::path::Path::new("tests/fixtures/bin")).unwrap();
    let d = ferrite::design::load_design(std::path::Path::new("tests/fixtures/design-ok.json")).unwrap();
    ferrite::design::validate(&d, &bin).unwrap();
    ferrite::compile::compile(&d, &bin).unwrap()
}

#[test]
fn footprints_have_no_library_only_nodes() {
    let out = compile_ok();
    let forms = sexp::parse(&out.board_text).unwrap();
    let Node::List(root) = &forms[0] else { panic!("no root") };
    let illegal = ["version", "generator", "generator_version"];
    for item in root {
        if item.head() == Some("footprint") {
            let Node::List(children) = item else { continue };
            for child in children {
                let head = child.head().unwrap_or("");
                assert!(
                    !illegal.contains(&head),
                    "footprint keeps illegal `({head} ...)` node"
                );
            }
        }
    }
}

#[test]
fn compiled_board_loads_in_kicad_cli() {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return;
    }
    let out = compile_ok();
    let dir = std::env::temp_dir().join(format!("ferrite-writer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("board.kicad_pcb");
    std::fs::write(&path, &out.board_text).unwrap();
    // Must LOAD and produce a DRC report (it will have unconnected nets: it is unrouted).
    let report = ferrite::gate::run_drc(&path).unwrap();
    assert!(report.unconnected_items > 0);
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --release writer_sanitize`
Expected: `footprints_have_no_library_only_nodes` FAIL (the three nodes are still cloned through); `compiled_board_loads_in_kicad_cli` FAIL (kicad-cli produces no report).

- [ ] **Step 3: Strip the three node kinds in `instantiate()`**

In `ferrite/src/compile.rs`, in the `for node in footprint.iter().skip(2)` loop, add explicit `match` arms that **skip** nodes whose `head()` is `"version"`, `"generator"`, or `"generator_version"` (do not `out.push` them), leaving the existing `fp_text` / `property` / `pad` / catch-all arms intact.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cd ferrite && cargo test --release writer_sanitize`
Expected: PASS (both tests).

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/compile.rs ferrite/tests/writer_sanitize.rs
git commit -m "fix(compile): strip footprint-only version/generator nodes"
```

---

### Task 2: Via geometry — raise to KiCad minimums

**Files:**
- Modify: `ferrite/src/router.rs:22-26` (constants `VIA_MM`, `VIA_DRILL_MM`, `PLANE_VIA_MM`, `PLANE_VIA_DRILL_MM`).
- Test: `ferrite/tests/router.rs` (add one test).

**Interfaces:**
- Consumes: `router::{VIA_MM, VIA_DRILL_MM, PLANE_VIA_MM, PLANE_VIA_DRILL_MM}` (already `pub`).
- Produces: via sizes `0.5 / 0.3 / 0.5 / 0.3` mm, used by `path_to_copper` (line ~1290) and the plane-fanout `Via` construction (line ~185).

- [ ] **Step 1: Write the failing test** in `ferrite/tests/router.rs`

```rust
#[test]
fn via_geometry_meets_kicad_minimums() {
    assert!(ferrite::router::VIA_MM >= 0.5, "VIA_MM {}", ferrite::router::VIA_MM);
    assert!(ferrite::router::VIA_DRILL_MM >= 0.3, "VIA_DRILL_MM {}", ferrite::router::VIA_DRILL_MM);
    assert!(ferrite::router::PLANE_VIA_MM >= 0.5, "PLANE_VIA_MM {}", ferrite::router::PLANE_VIA_MM);
    assert!(ferrite::router::PLANE_VIA_DRILL_MM >= 0.3, "PLANE_VIA_DRILL_MM {}", ferrite::router::PLANE_VIA_DRILL_MM);
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cd ferrite && cargo test --release router::via_geometry_meets_kicad_minimums`
Expected: FAIL (current values are 0.45 / 0.2 / 0.4 / 0.2).

- [ ] **Step 3: Change the four constants**

Set `VIA_MM = 0.5`, `VIA_DRILL_MM = 0.3`, `PLANE_VIA_MM = 0.5`, `PLANE_VIA_DRILL_MM = 0.3`.

- [ ] **Step 4: Run the test to verify it passes**

Run: `cd ferrite && cargo test --release router::via_geometry_meets_kicad_minimums`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/router.rs ferrite/tests/router.rs
git commit -m "fix(router): raise via sizes to KiCad minimums"
```

---

### Task 3: Clearance model — per-obstacle inflation

**Files:**
- Modify: `ferrite/src/router.rs` — add two helper fns and replace the six `(TRACK_MM + CLEARANCE_MM) / 2.0` sites.
- Test: inline `#[cfg(test)] mod tests` in `ferrite/src/router.rs`.

**Interfaces:**
- Consumes: `TRACK_MM`, `CLEARANCE_MM` (pub consts).
- Produces:
  - `fn track_inflation() -> f64` — `TRACK_MM + CLEARANCE_MM` (== 0.4 mm): the keep-out around a track's centreline so a new 0.2 mm track clears it by 0.2 mm edge-to-edge.
  - `fn pad_inflation() -> f64` — `CLEARANCE_MM + TRACK_MM / 2.0` (== 0.3 mm): the keep-out around a pad's copper edge.

- [ ] **Step 1: Write the failing unit test** (append to `ferrite/src/router.rs`)

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearance_inflation_is_per_obstacle_type() {
        assert_eq!(track_inflation(), 0.4);
        assert!((pad_inflation() - 0.3).abs() < 1e-9, "pad inflation {}", pad_inflation());
    }
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cd ferrite && cargo test --release router::tests::clearance_inflation_is_per_obstacle_type`
Expected: FAIL (functions do not exist).

- [ ] **Step 3: Add the helpers and replace the six sites**

Add the two `fn` bodies as specified above. Then replace every clearance-inflation site with the right helper:

| Location | Current | Replace with |
| --- | --- | --- |
| `build_blocked`, segment loop (~line 425) | `(TRACK_MM + CLEARANCE_MM) / 2.0` | `track_inflation()` |
| `build_blocked`, pad loop (~line 434) | `(TRACK_MM + CLEARANCE_MM) / 2.0` | `pad_inflation()` |
| `route_jobs`, `grid.paint_path` (~line 498) | `(TRACK_MM + CLEARANCE_MM) / 2.0` | `track_inflation()` |
| `route_job`, same-net pad `unpaint_rect` (~line 527) | `(TRACK_MM + CLEARANCE_MM) / 2.0` | `pad_inflation()` |
| `route_job`, same-net segment `unpaint_segment` (~line 538) | `(TRACK_MM + CLEARANCE_MM) / 2.0` | `track_inflation()` |
| `pad_escape_radius` (~line 745) | `(TRACK_MM + CLEARANCE_MM) / 2.0` | `pad_inflation()` |

Leave `usage()` (~line 905) unchanged: it feeds the retry *penalty*, not clearance, and is a heuristic. Via-to-track clearance is intentionally out of scope here (vias are painted as routed-path points; pre-existing vias are not painted — board-12 starts with none). Reopen only if Task 5's DRC still reports via clearance.

- [ ] **Step 4: Run the unit test and the router suite**

Run: `cd ferrite && cargo test --release router::tests::clearance_inflation_is_per_obstacle_type && cargo test --release router`
Expected: PASS for both.

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/router.rs
git commit -m "fix(router): per-obstacle clearance inflation"
```

---

### Task 4: `route-suite --gate` — kicad-cli DRC per board

**Files:**
- Modify: `ferrite/src/cli.rs` — `RouteSuite` gains `#[arg(long)] gate: bool`.
- Modify: `ferrite/src/suite.rs` — `SuiteOptions` gains `pub gate: bool`; `BoardResult` gains `#[serde(default)] pub drc: Option<BoardDrc>`; new `pub struct BoardDrc`; `run()` writes the routed board and runs DRC when `opts.gate`.
- Modify: `ferrite/src/lib.rs` — `cmd_route_suite` passes `gate` and, when set, exits non-zero if any board's DRC fails.
- Test: `ferrite/tests/suite.rs` (update the `board()`/`report()`/`opts()` helpers; add a serialization test) and `ferrite/tests/cli_route_suite.rs` (add a `--gate` test that skips without kicad-cli).

**Interfaces:**
- Consumes: `pcb::write::{append_segment, append_via}`, `pcb::sexp::to_string`, `gate::{run_drc, find_kicad_cli}`, `model::parse_board`.
- Produces:
  ```rust
  #[derive(Debug, Clone, Default, Serialize, Deserialize)]
  pub struct BoardDrc {
      pub unconnected_items: usize,
      pub drc_errors: usize,
      pub shorting_items: usize,
      pub clearance_violations: usize,
  }
  // BoardResult.drc: Option<BoardDrc>  (serde default -> old baselines still load)
  ```

- [ ] **Step 1: Write the failing tests**

In `ferrite/tests/suite.rs`, update the literal constructors `board()`, `report()`, and `opts()` for the new fields (`drc: None`, `gate: false`), then add:

```rust
#[test]
fn gate_flag_records_drc_counts_when_kicad_present() {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return;
    }
    let dir = tempdir("gate");
    let m = write_manifest(&dir, &fixtures(), &["led.kicad_pcb"]);
    let mut o = opts();
    o.gate = true;
    let r = run(&m, &o).unwrap();
    let drc = r.boards[0].drc.as_ref().expect("drc missing when gate on");
    assert_eq!(drc.shorting_items, 0);
    assert_eq!(drc.clearance_violations, 0);
}
```

In `ferrite/tests/cli_route_suite.rs`, add:

```rust
#[test]
fn route_suite_gate_flag_runs_drc() {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return;
    }
    // … same manifest setup as the existing test, then:
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["route-suite", "--manifest", manifest.to_str().unwrap(),
               "--out", first.to_str().unwrap(), "--no-ml", "--gate", "--json"])
        .output()
        .unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report["boards"][0]["drc"].is_object());
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cd ferrite && cargo test --release suite:: && cargo test --release cli_route_suite::`
Expected: compilation FAIL (new fields/symbols missing).

- [ ] **Step 3: Implement the gate wiring**

In `suite.rs`:
- Add `gate: bool` to `SuiteOptions`; add `BoardDrc`; add `drc: Option<BoardDrc>` to `BoardResult`.
- In `run()`, capture `let existing_segments = board.segments.len(); let existing_vias = board.vias.len();` before `router::route`. After routing and before `boards.push`, when `opts.gate`:
  - append `board.segments.iter().skip(existing_segments)` via `pcb::write::append_segment(&mut forms, seg)` and `board.vias.iter().skip(existing_vias)` via `append_via` (mirroring `cmd_route`),
  - write `pcb::sexp::to_string(&forms)` to `std::env::temp_dir().join(format!("ferrite-gate-{}-{}.kicad_pcb", std::process::id(), entry.name.replace(['/', '\\'], "_")))` (sanitise the board name so `boards/routed.kicad_pcb` does not become a subdirectory),
  - run `gate::run_drc(&tmp)`, map its `GateReport` into a `BoardDrc`, then `let _ = std::fs::remove_file(&tmp);`.
  - If `gate::run_drc` returns `Err`, propagate it (a `--gate` run that cannot DRC is a hard failure).

In `cli.rs`, add `#[arg(long)] gate: bool` to `RouteSuite`.

In `lib.rs` `cmd_route_suite`, thread `gate` into `SuiteOptions`; when `gate` is set, after building `report`, print a per-board DRC line and `std::process::exit(1)` if any board's `drc` has non-zero counts (shorts, clearance, errors, unconnected).

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cd ferrite && cargo test --release suite:: && cargo test --release cli_route_suite::`
Expected: PASS (gate tests skip if kicad-cli absent).

- [ ] **Step 5: Commit**

```bash
git add ferrite/src/cli.rs ferrite/src/suite.rs ferrite/src/lib.rs ferrite/tests/suite.rs ferrite/tests/cli_route_suite.rs
git commit -m "feat(suite): run kicad-cli DRC gate per board"
```

---

### Task 5: End-to-end acceptance on the macropad stand-in (board-12)

**Files:**
- Create: `ferrite/tests/fixtures/board-12.json` (copy of `eval/ab/board-12.json`).
- Test: `ferrite/tests/e2e_acceptance.rs` (new).

**Interfaces:**
- Consumes: `parts_bin::load_bin("parts")`, `design::load_design`, `compile::compile`, `placer::anneal`, `router::route`, `pcb::write::{append_segment, append_via}`, `pcb::sexp::to_string`, `gate::run_drc`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn board12_new_place_route_is_drc_clean() {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return;
    }
    let bin = ferrite::parts_bin::load_bin(std::path::Path::new("parts")).unwrap();
    let d = ferrite::design::load_design(std::path::Path::new("tests/fixtures/board-12.json")).unwrap();
    ferrite::design::validate(&d, &bin).unwrap();
    let compiled = ferrite::compile::compile(&d, &bin).unwrap();

    let mut forms = ferrite::pcb::sexp::parse(&compiled.board_text).unwrap();
    let mut board = ferrite::pcb::model::parse_board(&forms).unwrap();

    ferrite::placer::anneal(
        &mut board,
        &ferrite::placer::PlaceOptions { lock: vec!["J1".to_string()], no_ml: true, seed: 7, ..Default::default() },
        None,
    ).unwrap();
    // Sync the sexp tree to the annealed positions (mirrors cmd_place).
    for fp in &board.footprints {
        ferrite::pcb::write::set_footprint_at(&mut forms, &fp.reference, fp.at.0, fp.at.1, fp.rot).unwrap();
        ferrite::pcb::write::rewrite_pad_offsets(&mut forms, &fp.reference).unwrap();
    }
    let existing_segments = board.segments.len();
    let existing_vias = board.vias.len();
    ferrite::router::route(&mut board, &ferrite::router::RouteOptions { no_ml: true, ..Default::default() }, None).unwrap();

    for seg in board.segments.iter().skip(existing_segments) {
        ferrite::pcb::write::append_segment(&mut forms, seg).unwrap();
    }
    for via in board.vias.iter().skip(existing_vias) {
        ferrite::pcb::write::append_via(&mut forms, via).unwrap();
    }
    let dir = std::env::temp_dir().join(format!("ferrite-accept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("board-12.kicad_pcb");
    std::fs::write(&path, ferrite::pcb::sexp::to_string(&forms)).unwrap();

    let report = ferrite::gate::run_drc(&path).unwrap();
    assert_eq!(report.shorting_items, 0, "shorts remain");
    assert_eq!(report.clearance_violations, 0, "clearance violations remain");
    assert_eq!(report.unconnected_items, 0, "unrouted nets remain");
}
```

- [ ] **Step 2: Run the test and record the result**

Run: `cd ferrite && cargo test --release e2e_acceptance`
Expected: the `shorting_items` and `clearance_violations` assertions pass. If `unconnected_items` fails, record the count and the router's reported bottleneck failure kinds in the task notes — that is the trigger for the neck-down follow-up plan; do **not** weaken the assertion.

- [ ] **Step 3: Commit the fixture and test**

```bash
git add ferrite/tests/fixtures/board-12.json ferrite/tests/e2e_acceptance.rs
git commit -m "test: end-to-end new->place->route->gate acceptance"
```

---

### Task 6: Re-baseline the routing suite and record results

**Files:**
- Modify: `eval/routing/baseline-quick-2026-11-23.json`, `eval/routing/baseline-full-2026-11-23.json` (regenerated).
- Modify: `docs/superpowers/specs/2026-11-23-manufacturable-boards-results.md` (new results doc).

**Interfaces:**
- Consumes: the built binary `../target/release/ferrite`, manifests `eval/routing/quick.json` and `eval/routing/full.json`.

- [ ] **Step 1: Build release**

Run: `cd ferrite && cargo build --release`
Expected: builds clean.

- [ ] **Step 2: Regenerate the quick baseline**

Run: `cd ferrite && ../target/release/ferrite route-suite --manifest eval/routing/quick.json --out eval/routing/baseline-quick-2026-11-23.json --no-ml --json`
Expected: JSON written; note completion and any board-level DRC counts.

- [ ] **Step 3: Regenerate the full baseline**

Run: `cd ferrite && ../target/release/ferrite route-suite --manifest eval/routing/full.json --out eval/routing/baseline-full-2026-11-23.json --no-ml --json`
Expected: JSON written (≈ 7–8 min).

- [ ] **Step 4: Record results**

Write `docs/superpowers/specs/2026-11-23-manufacturable-boards-results.md` with: the before/after completion and unrouted-net numbers, the board-12 DRC counts (0 shorts / 0 clearance / unconnected count), and an explicit note that completion dropped (or held) as a result of the correct clearance model.

- [ ] **Step 5: Commit**

```bash
git add eval/routing/baseline-quick-2026-11-23.json eval/routing/baseline-full-2026-11-23.json docs/superpowers/specs/2026-11-23-manufacturable-boards-results.md
git commit -m "bench: re-baseline routing suite after clearance fix"
```

---

## Follow-up (not in this plan)

- **Neck-down / pad escape** for 0.4 mm-pitch QFN pads, triggered if Task 5 reports `unconnected_items > 0` on board-12. This is a distinct router-subsystem change and gets its own plan.
- **Milestone 2** (real macropad: add Kailh hotswap socket, MX switch, 3.3 V regulator, SPI flash, 12 MHz crystal to the parts bin and order) runs through the embedded SKILL.md workflow, not this code plan.
