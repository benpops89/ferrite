//! `ferrite init`: scaffold a project in the sibling `pcb/` workspace.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

const BRIEF: &str = r#"# Brief

What is this board for, what does it connect to, and what does "good" mean?
Write the product intent here before the spec.
"#;

const README: &str = r#"# <NAME>

## Layout

- `design/board.json` — canonical netlist and layout.
- `design/board.kicad_pcb` — generated/routed board.
- `design/board.kicad_pro` — KiCad project.
- `fab/` — the fabrication set uploaded to the assembler.
- `docs/` — spec, BOM, netlist, dev plan.

## Build

Run from the workspace root (the directory containing `pcb/`). The distribution
ships the parts bin as `parts/`; use `--bin` if it lives elsewhere.

```bash
P=pcb/<NAME>
ferrite new    --design $P/design/board.json --bin parts --out $P/design/board.kicad_pcb
ferrite place  --in $P/design/board.kicad_pcb --out $P/design/board.kicad_pcb
ferrite route  --in $P/design/board.kicad_pcb --out $P/design/board.kicad_pcb --staged
ferrite check  --design $P/design/board.json --bin parts
ferrite gate   --in $P/design/board.kicad_pcb
ferrite export --in $P/design/board.kicad_pcb --out $P/fab/
ferrite fab    --board $P/design/board.kicad_pcb --fab $P/fab/
```
"#;

const SPEC: &str = r#"# Specification and budgets

| Item | Value |
| --- | --- |
| Board | width × height mm, layers |
| Input | voltage, current |
| Rails | voltage / current / regulator |
| MCU | part and package |
| I/O | connectors, keys, sensors |
| Assembly | side, hand-soldered parts |
| Cost | ceiling for the first article |
"#;

const BOM: &str = r#"# BOM

| Refs | Value | Package | LCSC | Class | Notes |
| --- | --- | --- | --- | --- | --- |
"#;

const DEVPLAN: &str = r#"# Bring-up plan

1. Visual inspection.
2. Power rails, no load: expected voltages and current.
3. USB / programming.
4. Each peripheral.
5. Record measured values and rework.
"#;

const BOARD: &str = r#"{
  "board": { "width_mm": 50, "height_mm": 50, "layers": 2 },
  "parts": [],
  "nets": [],
  "no_connect": []
}
"#;

/// Create `<root>/<name>/` with the project skeleton. Refuses to overwrite.
pub fn init_project(root: &Path, name: &str) -> Result<PathBuf> {
    if !valid_name(name) {
        return Err(Error::msg(format!(
            "`{name}` is not a project name; use lowercase letters, digits, `-` or `_`"
        )));
    }
    let dir = root.join(name);
    if dir.exists() {
        return Err(Error::msg(format!(
            "project `{}` already exists",
            dir.display()
        )));
    }
    for sub in ["docs", "design", "fab", "firmware"] {
        std::fs::create_dir_all(dir.join(sub))?;
    }
    let files = [
        ("brief.md", BRIEF.replace("<NAME>", name)),
        ("README.md", README.replace("<NAME>", name)),
        ("docs/SPEC.md", SPEC.to_string()),
        ("docs/BOM.md", BOM.to_string()),
        ("docs/DEVPLAN.md", DEVPLAN.to_string()),
        ("design/board.json", BOARD.to_string()),
        ("firmware/README.md", "# Firmware\n\n`pins.h` goes here.\n".to_string()),
    ];
    for (relative, contents) in files {
        std::fs::write(dir.join(relative), contents)?;
    }
    std::fs::write(dir.join("fab/.gitkeep"), "")?;
    Ok(dir)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !name.starts_with('-')
}
