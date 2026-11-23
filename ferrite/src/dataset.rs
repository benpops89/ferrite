//! `ferrite export-dataset`: rasterize real boards into `.npz` training tensors.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use ndarray::Axis;

use crate::error::{Error, Result};
use crate::pcb::model::parse_board;
use crate::pcb::sexp;
use crate::raster::{board_to_input, board_to_target};

/// Minimum copper segments for a board to count as "routed".
pub const MIN_SEGMENTS: usize = 20;
/// Maximum tolerated outline aspect ratio.
pub const MAX_ASPECT: f64 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerFilter {
    Any,
    Two,
    Four,
}

#[derive(Debug, Clone, Default)]
pub struct DatasetReport {
    pub visited: usize,
    pub boards: usize,
    pub skipped: BTreeMap<String, usize>,
    pub files: Vec<PathBuf>,
}

pub fn export_dataset(
    in_dir: &Path,
    out_dir: &Path,
    layers: LayerFilter,
) -> Result<DatasetReport> {
    std::fs::create_dir_all(out_dir)?;
    let mut boards: Vec<PathBuf> = Vec::new();
    collect_boards(in_dir, &mut boards)?;
    boards.sort();

    let mut report = DatasetReport::default();
    let mut seen_sources: HashMap<u64, PathBuf> = HashMap::new();
    for path in boards {
        report.visited += 1;
        match export_one(&path, out_dir, layers, &mut seen_sources) {
            Ok(Outcome::Exported(written)) => {
                report.boards += 1;
                report.files.push(written);
            }
            Ok(Outcome::Skipped(reason)) => {
                *report.skipped.entry(reason.to_string()).or_insert(0) += 1;
            }
            Err((reason, _detail)) => {
                *report.skipped.entry(reason).or_insert(0) += 1;
            }
        }
    }
    Ok(report)
}

fn collect_boards(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if dir.is_file() {
        out.push(dir.to_path_buf());
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)
        .map_err(|e| Error::msg(format!("cannot read {}: {e}", dir.display())))?
    {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_boards(&path, out)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("kicad_pcb") {
            out.push(path);
        }
    }
    Ok(())
}

enum Outcome {
    Exported(PathBuf),
    Skipped(&'static str),
}

/// A stable, dependency-free content hash for source-board deduplication.
fn source_hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Returns a counted skip reason when filtered out, `Err` when unusable.
fn export_one(
    path: &Path,
    out_dir: &Path,
    layers: LayerFilter,
    seen_sources: &mut HashMap<u64, PathBuf>,
) -> std::result::Result<Outcome, (String, String)> {
    let bytes = std::fs::read(path)
        .map_err(|e| ("unreadable".to_string(), e.to_string()))?;
    let hash = source_hash(&bytes);
    if seen_sources.contains_key(&hash) {
        return Ok(Outcome::Skipped("duplicate-source"));
    }
    seen_sources.insert(hash, path.to_path_buf());
    let text = String::from_utf8(bytes)
        .map_err(|e| ("unreadable".to_string(), e.to_string()))?;
    let forms = sexp::parse(&text).map_err(|e| ("unparseable".to_string(), e.to_string()))?;
    let board = parse_board(&forms).map_err(|e| ("unparseable".to_string(), e.to_string()))?;

    let Some(outline) = board.outline else {
        return Ok(Outcome::Skipped("no-outline"));
    };
    if outline.w <= 0.0 || outline.h <= 0.0 {
        return Ok(Outcome::Skipped("zero-area-outline"));
    }
    let aspect = (outline.w / outline.h).max(outline.h / outline.w);
    if aspect > MAX_ASPECT {
        return Ok(Outcome::Skipped("extreme-aspect"));
    }
    if board.segments.len() < MIN_SEGMENTS {
        return Ok(Outcome::Skipped("too-few-segments"));
    }
    match layers {
        LayerFilter::Any => {}
        // The model is not layer-aware yet; both filters currently accept
        // any board, which is what the v1 dataset wants.
        LayerFilter::Two | LayerFilter::Four => {}
    }

    let x = board_to_input(&board).map_err(|e| ("rasterize:no-outline".to_string(), e.to_string()))?;
    // A sample with no pad signal cannot teach a placement prior; it is a
    // symptom of an unsupported source format or an off-board placement.
    if !x.index_axis(Axis(0), 0).iter().any(|v| *v > 0.0) {
        return Ok(Outcome::Skipped("no-pad-signal"));
    }
    let y = board_to_target(&board).map_err(|e| ("rasterize:no-outline".to_string(), e.to_string()))?;

    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("board");
    let written = out_dir.join(format!("{name}.npz"));
    let file = std::fs::File::create(&written)
        .map_err(|e| ("unwritable".to_string(), e.to_string()))?;
    let mut npz = ndarray_npy::NpzWriter::new(file);
    npz.add_array("x", &x)
        .map_err(|e| ("unwritable".to_string(), e.to_string()))?;
    npz.add_array("y", &y)
        .map_err(|e| ("unwritable".to_string(), e.to_string()))?;
    npz.finish()
        .map_err(|e| ("unwritable".to_string(), e.to_string()))?;
    Ok(Outcome::Exported(written))
}

/// Classify why a board was skipped, for the dataset report.
pub fn skip_reason_counts(report: &DatasetReport) -> String {
    if report.skipped.is_empty() {
        return "none".to_string();
    }
    report
        .skipped
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}
