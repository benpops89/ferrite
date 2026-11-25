//! `ferrite export`: JLCPCB-ready fab files.
//!
//! KiCad already knows how to write gerbers, drill files, a BOM, and a
//! pick-and-place file. ferrite's job is to drive it in one pass, in the layout
//! JLCPCB expects, and to report exactly what landed on disk.

use std::io::Write;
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
                "--use-drill-file-origin".into(),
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
                "--drill-origin".into(),
                "plot".into(),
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
        let excluded = fp.find_all("attr").iter().any(|a| {
            a.args()
                .iter()
                .filter_map(Node::atom)
                .any(|x| x == "dnp" || x == "exclude_from_bom")
        });
        if excluded {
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

/// Rewrite KiCad's `pos` CSV as JLCPCB's CPL template.
fn normalize_cpl(
    path: &Path,
    outline: crate::pcb::model::Rect,
    aux: Option<(f64, f64)>,
) -> Result<()> {
    let text = std::fs::read_to_string(path)?;
    let mut out = String::from("Designator,Val,Package,Mid X,Mid Y,Layer,Rotation\n");
    for line in text.lines().skip(1) {
        let fields = split_csv(line);
        if fields.len() < 7 {
            continue;
        }
        let px: f64 = fields[3].parse().unwrap_or(0.0);
        let py: f64 = fields[4].parse().unwrap_or(0.0);
        let rot: f64 = fields[5].parse::<f64>().unwrap_or(0.0).rem_euclid(360.0);
        // With a drill/place origin, the position file is already in the
        // board's bottom-left, Y-up frame. Without one, convert page coords.
        let (mid_x, mid_y) = match aux {
            Some(_) => (px, py),
            None => (px - outline.x, outline.y + outline.h + py),
        };
        let layer = if fields[6].eq_ignore_ascii_case("top") {
            "Top"
        } else {
            "Bottom"
        };
        out.push_str(&format!(
            "{},{},{},{:.4},{:.4},{},{:.4}\n",
            csv_field(&fields[0]),
            csv_field(&fields[1]),
            csv_field(&fields[2]),
            mid_x,
            mid_y,
            layer,
            rot
        ));
    }
    std::fs::write(path, out)?;
    Ok(())
}

pub(crate) fn split_csv(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut field)),
            other => field.push(other),
        }
    }
    fields.push(field);
    fields
}

/// The package README, as text. Kept a pure function so a test can pin what it
/// claims: the board file carries no surface finish, so the README must not
/// assert one — the finish is chosen in the order form.
pub fn fab_readme(name: &str, width: f64, height: f64, layers: usize) -> String {
    format!(
        "# {name} — JLCPCB fab package\n\n\
         Generated by ferrite on {}.\n\n\
         - Board: {width:.2} x {height:.2} mm, {layers} copper layers\n\
         - PCB: 1.6 mm FR-4, 1 oz outer copper; surface finish and solder-mask \
         colour are set in the order form — check the project spec.\n\
         - Assembly: front side only; CPL is front-only and excludes DNP parts\n\
         - Hand-solder: any DNP parts (hotswap sockets, connectors marked DNP)\n\
         - Verify part rotations in JLCPCB's placement preview before paying.\n\n\
         Files: gerbers, Excellon drill, BOM.csv, CPL.csv.\n",
        today_utc()
    )
}

fn write_readme(
    out_dir: &Path,
    board: &Path,
    parsed: &crate::pcb::model::Board,
    outline: crate::pcb::model::Rect,
) -> Result<()> {
    let name = board
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("board");
    let readme = fab_readme(name, outline.w, outline.h, parsed.layers as usize);
    std::fs::write(out_dir.join("README.md"), readme)?;
    Ok(())
}

fn package_fab(
    out_dir: &Path,
    board: &Path,
    parsed: &crate::pcb::model::Board,
    outline: crate::pcb::model::Rect,
) -> Result<PathBuf> {
    let stem = board
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("board");
    let zip_path = out_dir.join(format!("{stem}-fab-{}.zip", today_utc()));
    let _ = std::fs::remove_file(&zip_path);
    let file = std::fs::File::create(&zip_path)?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for path in collect_files(out_dir)? {
        if path == zip_path {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        if !is_fab_file(name) {
            continue;
        }
        zip.start_file(name, options)?;
        zip.write_all(&std::fs::read(&path)?)?;
    }
    // A tiny manifest next to the PDFs is handy for re-order audits.
    let manifest = format!(
        "{{\"board\":\"{}\",\"layers\":{},\"width_mm\":{},\"height_mm\":{},\"generated\":\"{}\"}}\n",
        board.display(),
        parsed.layers,
        outline.w,
        outline.h,
        today_utc()
    );
    zip.start_file("fab.json", options)?;
    zip.write_all(manifest.as_bytes())?;
    zip.finish()?;
    Ok(zip_path)
}

fn is_fab_file(name: &str) -> bool {
    name == "BOM.csv"
        || name == "CPL.csv"
        || name == "README.md"
        || name == "fab.json"
        || name.ends_with(".drl")
        || name.contains("_Cu.")
        || name.contains("_Mask.")
        || name.contains("_Silkscreen.")
        || name.contains("Edge_Cuts.")
}

fn today_utc() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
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

    let parsed = crate::pcb::model::parse_board(&sexp::parse(&board_text)?)?;
    let layer_list = if parsed.layers == 4 {
        "F.Cu,In1.Cu,In2.Cu,B.Cu,F.Mask,B.Mask,F.Silkscreen,B.Silkscreen,Edge.Cuts"
    } else {
        "F.Cu,B.Cu,F.Mask,B.Mask,F.Silkscreen,B.Silkscreen,Edge.Cuts"
    };
    let mut jobs = export_plan(&export_board, out_dir);
    if let Some(job) = jobs.iter_mut().find(|j| j.kind == FabJob::Gerbers) {
        let board_at = job.args.len() - 1;
        job.args.splice(
            board_at..board_at,
            ["--layers".to_string(), layer_list.to_string()],
        );
    }

    for job in jobs {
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
    // Normalize KiCad's position file to JLCPCB's CPL template: Mid X/Y from
    // the board's bottom-left with Y up, Top/Bottom layer names.
    let outline = parsed.outline.unwrap_or(crate::pcb::model::Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    });
    let cpl = out_dir.join("CPL.csv");
    if cpl.exists() {
        let aux = sexp::parse(&board_text)?
            .iter()
            .find(|n| n.head() == Some("kicad_pcb"))
            .and_then(|root| root.find("setup"))
            .and_then(|setup| setup.find("aux_axis_origin"))
            .and_then(|a| Some((a.arg_f64(0)?, a.arg_f64(1)?)));
        normalize_cpl(&cpl, outline, aux)?;
    }
    write_readme(out_dir, board, &parsed, outline)?;
    let zip = package_fab(out_dir, board, &parsed, outline)?;

    // The gerber job file is plot metadata, not a fab layer.
    for entry in std::fs::read_dir(out_dir)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("gbrjob") {
            let _ = std::fs::remove_file(path);
        }
    }
    if let Some(dir) = fill_dir {
        let _ = std::fs::remove_dir_all(dir);
    }

    let mut files = collect_files(out_dir)?;
    if !files.contains(&zip) {
        files.push(zip);
        files.sort();
    }
    Ok(ExportReport { files })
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
