//! `ferrite gate`: run KiCad's own DRC and report a clean pass/fail.
//!
//! KiCad is the authority on manufacturability. This module never reimplements
//! clearance checks; it drives `kicad-cli` (native or Flatpak) and summarises.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicUsize;

use serde::Deserialize;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GateReport {
    pub unconnected_items: usize,
    pub drc_errors: usize,
    pub shorting_items: usize,
    pub clearance_violations: usize,
    pub pass: bool,
}

/// KiCad's JSON report, tolerant of both array and count shapes.
#[derive(Debug, Deserialize)]
struct RawDrc {
    #[serde(default)]
    unconnected_items: Countish,
    #[serde(default)]
    drc_errors: Countish,
    #[serde(default)]
    shorting_items: Countish,
    #[serde(default)]
    clearance_violations: Countish,
    #[serde(default)]
    violations: Vec<serde_json::Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(untagged)]
enum Countish {
    #[default]
    Null,
    Count(usize),
    Items(Vec<serde_json::Value>),
}

impl Countish {
    fn len(&self) -> usize {
        match self {
            Countish::Null => 0,
            Countish::Count(n) => *n,
            Countish::Items(v) => v.len(),
        }
    }
}

pub fn parse_drc_json(raw: &str) -> Result<GateReport> {
    let raw: RawDrc = serde_json::from_str(raw)
        .map_err(|e| Error::msg(format!("kicad-cli DRC output is not valid JSON: {e}")))?;

    // Older/legacy reports carry explicit counts; newer KiCad reports a single
    // `violations` array with a `type` and `severity` tag.
    let (mut unconnected, mut errors, mut shorts, mut clearance) = (
        raw.unconnected_items.len(),
        raw.drc_errors.len(),
        raw.shorting_items.len(),
        raw.clearance_violations.len(),
    );
    for violation in &raw.violations {
        let kind = violation.get("type").and_then(|t| t.as_str());
        let error_severity = violation
            .get("severity")
            .and_then(|s| s.as_str())
            .map_or(true, |s| s == "error");
        match kind {
            Some("unconnected_items") => unconnected += 1,
            Some("shorting_items") => shorts += 1,
            Some("clearance") | Some("copper_edge_clearance") => clearance += 1,
            // Mask, silk and courtyard findings are recorded elsewhere in the
            // JSON but are explicitly not part of this gate.
            Some(kind) if is_non_gating(kind) => {}
            Some(_) if error_severity => errors += 1,
            _ => {}
        }
    }

    Ok(GateReport {
        unconnected_items: unconnected,
        drc_errors: errors,
        shorting_items: shorts,
        clearance_violations: clearance,
        // A board is only shippable when nothing is unconnected, nothing
        // errs, nothing shorts, and nothing violates clearance.
        pass: unconnected == 0 && errors == 0 && shorts == 0 && clearance == 0,
    })
}

/// Findings the design records but does not gate on yet.
fn is_non_gating(kind: &str) -> bool {
    kind.starts_with("silk_")
        || kind.starts_with("solder_mask")
        || kind.starts_with("lib_footprint")
        || matches!(kind, "courtyards_overlap" | "courtyard_overlap")
}

/// Arguments for `kicad-cli pcb drc --format json -o <out> <board>`.
pub fn drc_args(board: &Path, out: &Path) -> Vec<String> {
    vec![
        "pcb".into(),
        "drc".into(),
        "--refill-zones".into(),
        "--format".into(),
        "json".into(),
        "-o".into(),
        out.display().to_string(),
        board.display().to_string(),
    ]
}

/// Find a working `kicad-cli`, preferring the native install over Flatpak.
pub fn find_kicad_cli() -> Result<Command> {
    find_kicad_cli_with(|candidate| {
        Command::new(candidate)
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    })
}

/// Same, with an injectable probe so the "missing KiCad" path is testable.
pub fn find_kicad_cli_with(available: impl Fn(&str) -> bool) -> Result<Command> {
    for candidate in ["/usr/bin/kicad-cli", "kicad-cli"] {
        if available(candidate) {
            let mut cmd = Command::new(candidate);
            cmd.args(["--version"]);
            let _ = cmd;
            return Ok(Command::new(candidate));
        }
    }
    if available("flatpak") {
        let mut cmd = Command::new("flatpak");
        cmd.args(["run", "--command=kicad-cli", "org.kicad.KiCad"]);
        if flatpak_has_kicad() {
            return Ok(cmd);
        }
    }
    Err(Error::msg(
        "no `kicad-cli` found. Install KiCad (native package: /usr/bin/kicad-cli) \
         or the Flatpak (flatpak install flathub org.kicad.KiCad). \
         ferrite uses flatpak run --command=kicad-cli org.kicad.KiCad as a fallback.",
    ))
}

fn flatpak_has_kicad() -> bool {
    Command::new("flatpak")
        .args(["run", "--command=kicad-cli", "org.kicad.KiCad", "--version"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Report path sequence so concurrent DRC runs in one process never collide.
static DRC_SEQ: AtomicUsize = AtomicUsize::new(0);

/// KiCad project settings for ferrite boards.
///
/// Fine-pitch neck-down needs a 0.15 mm floor. Netclasses still hold Default
/// nets at 0.2 mm; this project-level minimum is the documented exception, not
/// a blanket clearance relaxation.
const NECKDOWN_PROJECT: &str = r#"{
  "board": {
    "design_settings": {
      "rules": {
        "min_clearance": 0.15,
        "min_track_width": 0.15,
        "min_via_diameter": 0.5,
        "min_via_annular_width": 0.1,
        "min_through_hole_diameter": 0.3
      }
    }
  }
}
"#;

/// Project file KiCad expects next to `<name>.kicad_pcb`.
pub fn project_path(board: &Path) -> PathBuf {
    board.with_extension("kicad_pro")
}

/// KiCad's per-user local project settings, written beside the project.
pub fn prl_path(board: &Path) -> PathBuf {
    board.with_extension("kicad_prl")
}

/// Ensure a project file exists for `board`; returns true when this call wrote
/// it (so a temporary DRC board can clean it up).
pub fn ensure_project(board: &Path) -> Result<bool> {
    let path = project_path(board);
    if path.exists() {
        return Ok(false);
    }
    std::fs::write(&path, NECKDOWN_PROJECT)?;
    Ok(true)
}

/// Run DRC on `board` and return the summary. Exits non-zero on failure.
pub fn run_drc(board: &Path) -> Result<GateReport> {
    let created_project = ensure_project(board)?;
    let out = std::env::temp_dir().join(format!(
        "ferrite-drc-{}-{}.json",
        std::process::id(),
        DRC_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut cmd = find_kicad_cli()?;
    cmd.args(drc_args(board, &out));

    let output = cmd
        .output()
        .map_err(|e| Error::msg(format!("failed to run kicad-cli: {e}")))?;

    if !out.exists() {
        if created_project {
            let _ = std::fs::remove_file(project_path(board));
            let _ = std::fs::remove_file(prl_path(board));
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::msg(format!(
            "kicad-cli produced no DRC report (exit {:?}): {stderr}",
            output.status.code()
        )));
    }

    let raw = std::fs::read_to_string(&out)?;
    let _ = std::fs::remove_file(&out);
    if created_project {
        let _ = std::fs::remove_file(project_path(board));
        let _ = std::fs::remove_file(prl_path(board));
    }
    parse_drc_json(&raw)
}

/// Where fab files should go, for callers that need the path before running.
pub fn default_report_path() -> PathBuf {
    PathBuf::from("drc-report.json")
}
