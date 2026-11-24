//! `ferrite fab`: verify a fabrication package against the routed board.
//!
//! The check is deliberately independent of KiCad: it reads the same BOM and
//! CPL that will be uploaded and compares them with the board's footprints,
//! origin, DNP flags and outline.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::export::split_csv;
use crate::pcb::model::{parse_board, Board, Rect};
use crate::pcb::sexp;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FabReport {
    pub checked: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl FabReport {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

pub fn check(board_path: &Path, fab_dir: &Path) -> Result<FabReport> {
    let text = std::fs::read_to_string(board_path)?;
    let forms = sexp::parse(&text)?;
    let board = parse_board(&forms)?;
    let outline = board
        .outline
        .ok_or_else(|| Error::msg("board has no Edge.Cuts outline"))?;
    let aux = forms
        .iter()
        .find(|n| n.head() == Some("kicad_pcb"))
        .and_then(|root| root.find("setup"))
        .and_then(|setup| setup.find("aux_axis_origin"))
        .and_then(|a| Some((a.arg_f64(0)?, a.arg_f64(1)?)));

    let mut report = FabReport::default();
    let bom = fab_dir.join("BOM.csv");
    let cpl = fab_dir.join("CPL.csv");
    for (name, path) in [("BOM.csv", &bom), ("CPL.csv", &cpl), ("README.md", &fab_dir.join("README.md"))] {
        if !path.exists() {
            report.errors.push(format!("missing {name}"));
        }
    }

    let zip = find_zip(fab_dir, &mut report);
    if let Some(zip) = &zip {
        check_zip(zip, &mut report)?;
    }

    if bom.exists() {
        check_bom(&bom, &board, &mut report)?;
    }
    if cpl.exists() {
        check_cpl(&cpl, &board, outline, aux, &mut report)?;
    }

    report.checked = board.footprints.len();
    report.errors.sort();
    report.warnings.sort();
    Ok(report)
}

fn find_zip(dir: &Path, report: &mut FabReport) -> Option<PathBuf> {
    let mut zips: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()) == Some("zip")
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.contains("-fab-"))
        })
        .collect();
    zips.sort();
    if zips.is_empty() {
        report.errors.push("missing *-fab-*.zip".into());
        None
    } else {
        if zips.len() > 1 {
            report.warnings.push(format!(
                "{} fab zips present; checking {}",
                zips.len(),
                zips[0].display()
            ));
        }
        Some(zips.remove(0))
    }
}

fn check_zip(path: &Path, report: &mut FabReport) -> Result<()> {
    let file = std::fs::File::open(path)?;
    let archive = zip::ZipArchive::new(file)
        .map_err(|e| Error::msg(format!("cannot read {}: {e}", path.display())))?;
    let names: Vec<String> = archive.file_names().map(str::to_string).collect();
    for required in ["BOM.csv", "CPL.csv", "README.md"] {
        if !names.iter().any(|n| n == required) {
            report.errors.push(format!("zip is missing {required}"));
        }
    }
    for (label, needle) in [
        ("copper gerber", "_Cu."),
        ("mask gerber", "_Mask."),
        ("edge gerber", "Edge_Cuts."),
    ] {
        if !names.iter().any(|n| n.contains(needle)) {
            report.errors.push(format!("zip is missing a {label}"));
        }
    }
    if !names.iter().any(|n| n.ends_with(".drl")) {
        report.errors.push("zip is missing the drill file".into());
    }
    Ok(())
}

fn check_bom(path: &Path, board: &Board, report: &mut FabReport) -> Result<()> {
    let text = std::fs::read_to_string(path)?;
    let mut lines = text.lines();
    let header = lines.next().unwrap_or("");
    if header != "Comment,Designator,Footprint,LCSC" {
        report
            .errors
            .push(format!("BOM header is `{header}`, expected the JLCPCB template"));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let fields = split_csv(line);
        if fields.len() < 4 {
            report.errors.push(format!("BOM row has {} fields: {line}", fields.len()));
            continue;
        }
        if fields[3].trim().is_empty() {
            report.errors.push(format!("BOM row has no LCSC: {line}"));
        }
        for reference in fields[1].split(',') {
            let reference = reference.trim();
            if reference.is_empty() {
                continue;
            }
            if !seen.insert(reference.to_string()) {
                report.errors.push(format!("BOM lists {reference} twice"));
            }
            match board.footprints.iter().find(|f| f.reference == reference) {
                None => report.errors.push(format!("BOM lists unknown part {reference}")),
                Some(f) if f.dnp => report
                    .errors
                    .push(format!("BOM lists hand-solder/DNP part {reference}")),
                Some(_) => {}
            }
        }
    }
    for fp in board.footprints.iter().filter(|f| !f.dnp) {
        if !seen.contains(&fp.reference) {
            report.errors.push(format!("BOM is missing {}", fp.reference));
        }
    }
    Ok(())
}

fn check_cpl(
    path: &Path,
    board: &Board,
    outline: Rect,
    aux: Option<(f64, f64)>,
    report: &mut FabReport,
) -> Result<()> {
    let text = std::fs::read_to_string(path)?;
    let mut lines = text.lines();
    let header = lines.next().unwrap_or("");
    if header != "Designator,Val,Package,Mid X,Mid Y,Layer,Rotation" {
        report.errors.push(format!(
            "CPL header is `{header}`, expected the JLCPCB template"
        ));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let fields = split_csv(line);
        if fields.len() < 7 {
            report.errors.push(format!("CPL row has {} fields: {line}", fields.len()));
            continue;
        }
        let reference = fields[0].trim();
        let Ok(x) = fields[3].trim().parse::<f64>() else {
            report.errors.push(format!("CPL Mid X is not a number: {line}"));
            continue;
        };
        let Ok(y) = fields[4].trim().parse::<f64>() else {
            report.errors.push(format!("CPL Mid Y is not a number: {line}"));
            continue;
        };
        if fields[5] != "Top" {
            report
                .errors
                .push(format!("CPL {reference} is not on Top: {}", fields[5]));
        }
        if fields[6].trim().parse::<f64>().is_err() {
            report.errors.push(format!("CPL {reference} has no numeric rotation"));
        }
        if !seen.insert(reference.to_string()) {
            report.errors.push(format!("CPL lists {reference} twice"));
        }
        let Some(fp) = board.footprints.iter().find(|f| f.reference == reference) else {
            report.errors.push(format!("CPL lists unknown part {reference}"));
            continue;
        };
        if fp.dnp {
            report
                .errors
                .push(format!("CPL lists hand-solder/DNP part {reference}"));
        }
        let (expected_x, expected_y) = match aux {
            Some((ax, ay)) => (fp.at.0 - ax, ay - fp.at.1),
            None => (fp.at.0 - outline.x, outline.y + outline.h - fp.at.1),
        };
        if (x - expected_x).abs() > 0.05 || (y - expected_y).abs() > 0.05 {
            report.errors.push(format!(
                "CPL {reference} is at ({x:.3},{y:.3}), expected ({expected_x:.3},{expected_y:.3}); check the board origin"
            ));
        }
        if x < -0.05 || y < -0.05 || x > outline.w + 0.05 || y > outline.h + 0.05 {
            report
                .errors
                .push(format!("CPL {reference} is outside the board outline"));
        }
    }
    for fp in board.footprints.iter().filter(|f| !f.dnp) {
        if !seen.contains(&fp.reference) {
            report.errors.push(format!("CPL is missing {}", fp.reference));
        }
    }
    Ok(())
}
