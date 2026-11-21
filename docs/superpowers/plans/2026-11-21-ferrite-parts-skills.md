# ferrite Parts & Skills Tooling Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship the agent-facing tooling — the embedded eight-stage `SKILL.md` installer, the offline JLCPCB parts search, and the seeded curated parts bin that `ferrite new` compiles against.

**Architecture:** `skills.rs` embeds `skills/ferrite/SKILL.md` via `include_str!` and installs it for a chosen agent/scope (interactive via `dialoguer`, or flags). `parts.rs` downloads and searches the Basic+Preferred CSV from `cdfer/jlcpcb-parts-database`. `parts/` holds the curated bin (`parts.json` + `.kicad_mod` footprints) consumed by the compiler core's `parts_bin.rs`.

**Tech Stack:** Rust (as in the core plan) + `dialoguer`, `dirs`; a CSV reader (hand-rolled or `csv` crate); no runtime Python.

**Spec:** `docs/superpowers/specs/2026-11-21-ferrite-design.md`

## Global Constraints

- Workspace is side-by-side: Rust crate at `ferrite/`, Python at `sinter/`. Rust crate paths in Files blocks (`src/`, `tests/`, `skills/`, `parts/`) are relative to `ferrite/`.
- `SKILL.md` is embedded via `include_str!("../skills/ferrite/SKILL.md")` — the binary and the skill are version-locked; installing overwrites idempotently.
- Default target is `.agents/skills/ferrite/SKILL.md` (cross-agent standard); other targets: `.claude/skills/ferrite/SKILL.md`, `.cursor/skills/ferrite/SKILL.md`.
- JLCPCB parts source: `cdfer/jlcpcb-parts-database` Basic+Preferred CSV (~3MB). Search is always local; the JLCPCB Open Platform API has **no search endpoint** and is used only for per-part live stock.
- **JLCPCB assembly stock ≠ LCSC retail stock** — `parts stock` must label which pool it reports.
- Curated bin entries are pinned to a JLCPCB part (`lcsc`, `basic`) and a verified `.kicad_mod`; no bin entry without both.

## Review Focus

The five failure modes most likely to bite that no task's normal tests exercise:

1. Skill installed to the wrong path for a target/scope → test asserts the exact path per target×scope. *(Task 1)*
2. Overwriting a user's edited skill → idempotent overwrite is intended (version-locked), but the test confirms the embedded content is authoritative. *(Task 1)*
3. `parts refresh` with no network → errors cleanly and leaves any cached CSV intact. *(Task 2)*
4. A bin footprint ferrite can't parse → seeding validates every `.kicad_mod` parses; `new` fails loudly on a bad bin. *(Task 4)*
5. Stock report confusing assembly vs retail pools → `parts stock` returns both fields, labeled, with a `source` field. *(Task 3)*

---

### Task 1: SKILL.md + installer

**Files:**
- Create: `skills/ferrite/SKILL.md`
- Create: `src/skills.rs`
- Modify: `src/main.rs` (wire `skills install`)
- Test: `tests/skills.rs`

**Interfaces:**
- Produces:
```rust
pub const SKILL_MD: &str = include_str!("../skills/ferrite/SKILL.md");
pub enum Target { Agents, Claude, Cursor, Custom(PathBuf) }
pub enum Scope { Local, Global }
pub fn install(target: &Target, scope: &Scope, yes: bool) -> Result<PathBuf>;  // interactive select when !yes && stdin is a TTY
pub fn destination(target: &Target, scope: &Scope) -> PathBuf;
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn installs_to_expected_path() {
    let dst = install(&Target::Custom(tmp), &Scope::Local, true).unwrap();
    let written = std::fs::read_to_string(&dst).unwrap();
    assert_eq!(written, SKILL_MD);                       // embedded content is authoritative
    assert!(written.contains("Stage 05"));               // 8-stage pipeline present
    assert!(written.contains("ferrite gate"));           // geometry stage names present
}
#[test]
fn destination_paths_are_correct() {
    assert_eq!(destination(&Target::Agents, &Scope::Local), PathBuf::from(".agents/skills/ferrite/SKILL.md"));
    assert_eq!(destination(&Target::Claude, &Scope::Local), PathBuf::from(".claude/skills/ferrite/SKILL.md"));
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test skills`
Expected: FAIL.

- [ ] **Step 3: Implement `skills/ferrite/SKILL.md` + `skills.rs`**

Write the `SKILL.md` from the design doc's stage table: `brief.md` in → eight stages (01 spec `docs/SPEC.md`, 02 architecture `docs/SUBSYSTEMS.md`, 03 parts `docs/BOM.md`, 04 netlist `design/board.json` + `docs/NETLIST.md`, 05 layout `design/board.kicad_pcb` with DRC ⬛, 06 outputs `fab/`, 07 firmware `firmware/pins.h`, 08 dev plan `docs/DEVPLAN.md`), each with its gate, the "pause for human review" rule, one-commit-per-stage, `DECISIONS.md`/`CHANGELOG.md`, and the standing rules (never invent a part not in the bin; never hand-edit the board S-expr). `skills.rs` implements `install` (mkdir -p + write) with `dialoguer::Select`/`Input` when interactive and flags otherwise.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test skills`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add skills/ferrite/SKILL.md src/skills.rs src/main.rs tests/skills.rs
git commit -m "feat: embed and install eight-stage SKILL.md"
```

### Task 2: JLCPCB parts refresh + search

**Files:**
- Create: `src/parts.rs`
- Modify: `src/main.rs` (wire `parts refresh` / `parts search`)
- Create: `tests/fixtures/basic_parts.csv` (tiny sample)
- Test: `tests/parts.rs`

**Interfaces:**
- Produces:
```rust
pub struct JlcPart { pub lcsc: String, pub value: String, pub package: String, pub basic: bool }
pub fn refresh(cache: &Path) -> Result<PathBuf>;          // download Basic+Preferred CSV, atomically replace cache
pub fn search(cache: &Path, query: &str) -> Result<Vec<JlcPart>>;  // case-insensitive substring over value+package+lcsc
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn searches_fixture_csv() {
    let hits = search(Path::new("tests/fixtures/basic_parts.csv"), "ESP32").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].lcsc, "C701341");
    assert!(hits[0].basic);
}
#[test]
fn basic_only_filter() {
    // search with basic-only flag returns only basic==true rows
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test parts`
Expected: FAIL.

- [ ] **Step 3: Implement `parts.rs`**

`refresh` fetches the pinned `cdfer` Basic+Preferred CSV URL (via `ureq` or a minimal HTTPS client — add the dependency), writes to a temp file, then renames into place. `search` streams the CSV and matches `query` case-insensitively across `value`/`package`/`lcsc`, with an optional `--basic-only` flag. Cache lives at `~/.cache/ferrite/parts.csv` (via `dirs`).

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test parts`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/parts.rs src/main.rs tests/fixtures/basic_parts.csv tests/parts.rs
git commit -m "feat: offline JLCPCB parts refresh and search"
```

### Task 3: Per-part live stock (optional)

**Files:**
- Modify: `src/parts.rs`
- Modify: `src/main.rs` (wire `parts stock <lcsc>`)
- Test: `tests/parts_stock.rs`

**Interfaces:**
- Produces:
```rust
pub struct StockReport { pub lcsc: String, pub assembly_stock: Option<u64>, pub retail_stock: Option<u64>, pub source: String }  // "live-api" | "local-db"
pub fn stock(cache: &Path, lcsc: &str) -> Result<StockReport>;
```

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn stock_falls_back_to_local_without_key() {
    let r = stock(Path::new("tests/fixtures/basic_parts.csv"), "C701341").unwrap();
    assert_eq!(r.source, "local-db");         // no API key -> local snapshot, clearly labeled
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test parts_stock`
Expected: FAIL.

- [ ] **Step 3: Implement `stock`**

If an API key env var is set (e.g. `JLCPCB_API_KEY`), call `getComponentDetailByCode` for live assembly stock; otherwise return the local snapshot row with `source = "local-db"` and `assembly_stock = None`. Always label the pool in output (assembly vs retail).

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test parts_stock`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/parts.rs src/main.rs tests/parts_stock.rs
git commit -m "feat: per-part stock lookup with local fallback"
```

### Task 4: Seed the curated parts bin

**Files:**
- Create: `parts/parts.json`
- Create: `parts/footprints/*.kicad_mod` — starter set: `esp32-wroom-32d`, `rp2040` (QFN-56), `nrf52840` (module), `usb-c-16p`, `res-0402`, `cap-0402`, `led-0603`, `sw-tactile`
- Test: `tests/bin_seed.rs`

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn seeded_bin_loads_and_validates() {
    let bin = load_bin(Path::new("parts")).unwrap();
    assert!(bin.parts.len() >= 8);
    for p in bin.parts.values() {
        assert!(!p.lcsc.is_empty());
        // every footprint parses as an S-expression with a (module ...) root
        assert!(p.footprint is parseable);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test bin_seed`
Expected: FAIL (bin not seeded).

- [ ] **Step 3: Seed the bin**

Obtain verified `.kicad_mod` footprints for the starter set from a pinned source (JLCPCB-KiCad-Library at a fixed commit, or `easyeda2kicad`), write `parts/parts.json` mapping each `name → { lcsc, value, package, basic, footprint }` to a JLCPCB basic part, and commit both. Every footprint must round-trip through `sexp::parse`. Prefer JLCPCB **basic** parts so assembly carries no loading fee.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test bin_seed`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add parts/
git commit -m "feat: seed curated parts bin with verified footprints"
```

### Task 5: End-to-end tooling smoke

**Files:**
- Modify: `tests/e2e_tooling.rs`

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn skill_parts_new_smoke() {
    // install SKILL.md to temp dir; search parts for a seeded bin name; compile a 1-part netlist from the seeded bin
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test e2e_tooling`
Expected: FAIL.

- [ ] **Step 3: Implement the smoke driver**

Compose `skills::install`, `parts::search`, and `compile` (core plan) with the seeded bin: install the skill, search for an entry by value, and compile a minimal netlist referencing that bin entry.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --test e2e_tooling`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add tests/e2e_tooling.rs
git commit -m "test: skills + parts + new end-to-end smoke"
```
