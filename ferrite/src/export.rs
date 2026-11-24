//! `ferrite export`: JLCPCB-ready fab files.
//!
//! KiCad already knows how to write gerbers, drill files, a BOM, and a
//! pick-and-place file. ferrite's job is to drive it in one pass, in the layout
//! JLCPCB expects, and to report exactly what landed on disk.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};
use crate::pcb::sexp::{self, Node};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FabJob {
    Gerbers,
    Drill,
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
                "--side".into(),
                "front".into(),
                "--exclude-dnp".into(),
                board_arg,
            ],
        },
    ]
}

/// One grouped JLCPCB BOM line: parts that share value, footprint and LCSC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomLine {
    pub references: Vec<String>,
    pub value: String,
    pub footprint: String,
    pub lcsc: String,
}

/// Build JLCPCB BOM lines from parsed board S-expressions.
///
/// KiCad 10 no longer exports a BOM from a board, so ferrite reads its own
/// footprints: value, footprint name, the `LCSC` property, and DNP. Hand-
/// soldered parts carry `(dnp yes)` and are skipped.
pub fn bom_lines(root: &Node) -> Vec<BomLine> {
    use std::collections::BTreeMap;

    let mut groups: BTreeMap<(String, String, String), Vec<String>> = BTreeMap::new();
    for fp in root.find_all("footprint") {
        if fp
            .find_all("attr")
            .iter()
            .any(|a| a.args().iter().filter_map(Node::atom).any(|x| x == "dnp"))
        {
            continue;
        }
        let Some(reference) = property(fp, "Reference").or_else(|| fp_text(fp, "reference")) else {
            continue;
        };
        let value = property(fp, "Value")
            .or_else(|| fp_text(fp, "value"))
            .unwrap_or("")
            .to_string();
        let footprint = fp.arg_atom(0).unwrap_or("").to_string();
        let lcsc = property(fp, "LCSC").unwrap_or("").to_string();
        groups
            .entry((value, footprint, lcsc))
            .or_default()
            .push(reference.to_string());
    }

    groups
        .into_iter()
        .map(|((value, footprint, lcsc), mut references)| {
            references.sort();
            references.dedup();
            BomLine { references, value, footprint, lcsc }
        })
        .collect()
}

fn property<'a>(fp: &'a Node, key: &str) -> Option<&'a str> {
    fp.find_all("property")
        .into_iter()
        .find(|p| p.arg_atom(0) == Some(key))
        .and_then(|p| p.arg_atom(1))
}

fn fp_text<'a>(fp: &'a Node, kind: &str) -> Option<&'a str> {
    fp.find_all("fp_text")
        .into_iter()
        .find(|t| t.arg_atom(0) == Some(kind))
        .and_then(|t| t.arg_atom(1))
}

/// JLCPCB's BOM columns: Comment, Designator, Footprint, LCSC.
pub fn jlc_bom_csv(lines: &[BomLine]) -> String {
    let mut out = String::from("Comment,Designator,Footprint,LCSC\n");
    for line in lines {
        out.push_str(&format!(
            "{},{},{},{}\n",
            csv_field(&line.value),
            csv_field(&line.references.join(",")),
            csv_field(&line.footprint),
            csv_field(&line.lcsc)
        ));
    }
    out
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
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

    // A zone is only copper after KiCad fills it. Fill a temporary copy so the
    // source board is never rewritten by an export.
    let board_text = std::fs::read_to_string(board)?;
    let mut export_board = board.to_path_buf();
    let mut fill_dir: Option<PathBuf> = None;
    if board_text.contains("(zone ") {
        let dir = std::env::temp_dir().join(format!("ferrite-export-fill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let name = board
            .file_name()
            .ok_or_else(|| Error::msg("board path has no file name"))?;
        let filled = dir.join(name);
        std::fs::copy(board, &filled)?;
        let report = dir.join("fill.json");
        // The DRC exit status is not the fill status; verify the polygon instead.
        let _ = Command::new(&cli)
            .args([
                "pcb",
                "drc",
                "--refill-zones",
                "--save-board",
                "--format",
                "json",
                "-o",
                report.to_str().unwrap_or_default(),
                filled.to_str().unwrap_or_default(),
            ])
            .output()
            .map_err(|e| Error::msg(format!("failed to run kicad-cli: {e}")))?;
        let filled_text = std::fs::read_to_string(&filled)?;
        if !filled_text.contains("filled_polygon") {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(Error::msg(
                "kicad-cli did not fill the board's zones; refusing to export bare copper",
            ));
        }
        export_board = filled;
        fill_dir = Some(dir);
    }

    for job in export_plan(&export_board, out_dir) {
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

    // KiCad 10 has no board-BOM subcommand; write JLCPCB's grouped BOM here.
    let root = sexp::parse_one(&board_text)?;
    std::fs::write(out_dir.join("BOM.csv"), jlc_bom_csv(&bom_lines(&root)))?;
    if let Some(dir) = fill_dir {
        let _ = std::fs::remove_dir_all(dir);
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
