//! `ferrite export`: JLCPCB-ready fab files.
//!
//! KiCad already knows how to write gerbers, drill files, a BOM, and a
//! pick-and-place file. ferrite's job is to drive it in one pass, in the layout
//! JLCPCB expects, and to report exactly what landed on disk.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FabJob {
    Gerbers,
    Drill,
    Bom,
    Position,
}

#[derive(Debug, Clone)]
pub struct PlannedJob {
    pub kind: FabJob,
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ExportReport {
    pub files: Vec<PathBuf>,
}

/// The commands we will run, in order, for a given board and output directory.
pub fn export_plan(board: &Path, out_dir: &Path) -> Vec<PlannedJob> {
    let board_arg = board.display().to_string();
    let out = out_dir.display().to_string();

    vec![
        PlannedJob {
            kind: FabJob::Gerbers,
            args: vec![
                "pcb".into(),
                "export".into(),
                "gerbers".into(),
                "--output".into(),
                format!("{out}/"),
                board_arg.clone(),
            ],
        },
        PlannedJob {
            kind: FabJob::Drill,
            args: vec![
                "pcb".into(),
                "export".into(),
                "drill".into(),
                "--output".into(),
                format!("{out}/"),
                "--format".into(),
                "excellon".into(),
                board_arg.clone(),
            ],
        },
        PlannedJob {
            kind: FabJob::Bom,
            args: vec![
                "pcb".into(),
                "export".into(),
                "bom".into(),
                "--output".into(),
                format!("{out}/BOM.csv"),
                "--fields".into(),
                "Reference,Value,Footprint,${LCSC}".into(),
                board_arg.clone(),
            ],
        },
        PlannedJob {
            kind: FabJob::Position,
            args: vec![
                "pcb".into(),
                "export".into(),
                "pos".into(),
                "--output".into(),
                format!("{out}/CPL.csv"),
                "--format".into(),
                "csv".into(),
                "--units".into(),
                "mm".into(),
                "--use-drill-file-origin".into(),
                board_arg,
            ],
        },
    ]
}

/// One BOM row in JLCPCB's expected column order.
pub fn jlc_bom_row(reference: &str, value: &str, footprint: &str, lcsc: &str) -> String {
    format!("{reference},{value},{footprint},{lcsc}")
}

pub fn run_export(board: &Path, out_dir: &Path) -> Result<ExportReport> {
    run_export_with(board, out_dir, None)
}

/// Run every fab job. `prepend_path` exists so tests can supply a stub
/// `kicad-cli` without touching the real one.
pub fn run_export_with(
    board: &Path,
    out_dir: &Path,
    prepend_path: Option<PathBuf>,
) -> Result<ExportReport> {
    if !board.exists() {
        return Err(Error::msg(format!("no board at {}", board.display())));
    }
    std::fs::create_dir_all(out_dir)?;

    let cli = if let Some(dir) = prepend_path {
        let path = dir.join("kicad-cli");
        if path.exists() {
            path
        } else {
            crate::gate::find_kicad_cli()?.get_program().into()
        }
    } else {
        crate::gate::find_kicad_cli()?.get_program().into()
    };

    for job in export_plan(board, out_dir) {
        let output = Command::new(&cli)
            .args(&job.args)
            .output()
            .map_err(|e| Error::msg(format!("failed to run kicad-cli: {e}")))?;
        if !output.status.success() {
            return Err(Error::msg(format!(
                "kicad-cli {:?} failed (exit {:?}): {}",
                job.kind,
                output.status.code(),
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
    }

    Ok(ExportReport {
        files: collect_files(out_dir)?,
    })
}

fn collect_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() {
            files.push(path);
        }
    }
    files.sort();
    Ok(files)
}
