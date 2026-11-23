//! A reproducible routing benchmark: run the router over a manifest of real
//! boards and record completion, wirelength, runtime, and failure telemetry.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::gate;
use crate::ml;
use crate::pcb::{model, sexp, write};
use crate::router::{self, Layers, NetAttempt, RouteOptions};

/// Unique temp-board sequence so parallel/duplicate suite runs do not collide.
static BOARD_SEQ: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub board_root: PathBuf,
    pub boards: Vec<ManifestBoard>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestBoard {
    pub name: String,
    pub class: String,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SuiteOptions {
    pub layers: Layers,
    pub no_ml: bool,
    pub timeout_ms: u64,
    pub retry_budget_ms: u64,
    pub commit: String,
    pub command: String,
    /// Run `kicad-cli pcb drc` on each routed board.
    pub gate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    pub commit: String,
    pub version: String,
    pub manifest: String,
    pub manifest_path: String,
    pub timeout_ms: u64,
    pub retry_budget_ms: u64,
    pub grid_mm: f64,
    pub track_mm: f64,
    pub clearance_mm: f64,
    pub command: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BoardDrc {
    pub unconnected_items: usize,
    pub drc_errors: usize,
    pub shorting_items: usize,
    pub clearance_violations: usize,
}

impl BoardDrc {
    pub fn is_clean(&self) -> bool {
        self.unconnected_items == 0
            && self.drc_errors == 0
            && self.shorting_items == 0
            && self.clearance_violations == 0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardResult {
    pub name: String,
    pub class: String,
    pub fully_routed: bool,
    pub routed: usize,
    pub unrouted_nets: Vec<String>,
    pub wirelength_mm: f64,
    pub vias: usize,
    pub plane_vias: usize,
    pub runtime_ms: u64,
    pub timed_out: bool,
    pub passes: usize,
    pub rips: usize,
    pub attempts: Vec<NetAttempt>,
    /// KiCad's DRC summary, present only when the suite ran with `--gate`.
    #[serde(default)]
    pub drc: Option<BoardDrc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClassSummary {
    pub boards: usize,
    pub fully_routed: usize,
    pub unrouted_nets: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Summary {
    pub boards: usize,
    pub fully_routed: usize,
    pub partial: usize,
    pub timed_out: usize,
    pub unrouted_nets: usize,
    pub wirelength_mm: f64,
    pub runtime_median_ms: u64,
    pub runtime_p90_ms: u64,
    pub runtime_max_ms: u64,
    pub by_class: BTreeMap<String, ClassSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuiteReport {
    pub header: Header,
    pub boards: Vec<BoardResult>,
    pub summary: Summary,
}

/// Read a manifest and resolve `board_root` against the manifest's directory.
pub fn load_manifest(path: &Path) -> Result<Manifest> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| Error::msg(format!("cannot read manifest {}: {e}", path.display())))?;
    let mut manifest: Manifest = serde_json::from_str(&text)
        .map_err(|e| Error::msg(format!("cannot parse manifest {}: {e}", path.display())))?;
    if manifest.version != 1 {
        return Err(Error::msg(format!(
            "unsupported manifest version {} in {}",
            manifest.version,
            path.display()
        )));
    }
    let mut seen = std::collections::HashSet::new();
    for board in &manifest.boards {
        if !seen.insert(board.name.clone()) {
            return Err(Error::msg(format!(
                "duplicate board `{}` in {}",
                board.name,
                path.display()
            )));
        }
    }
    if manifest.board_root.is_relative() {
        if let Some(parent) = path.parent() {
            manifest.board_root = parent.join(&manifest.board_root);
        }
    }
    Ok(manifest)
}

fn board_path(root: &Path, name: &str) -> PathBuf {
    if name.ends_with(".kicad_pcb") {
        root.join(name)
    } else {
        root.join(format!("{name}.kicad_pcb"))
    }
}

/// Route every board in the manifest, in order.
///
/// Boards are independent, so `--no-ml` runs (the benchmark case) use a small
/// worker pool. Routing results and per-board runtimes are unchanged; only
/// wall-clock time drops.
pub fn run(manifest_path: &Path, opts: &SuiteOptions) -> Result<SuiteReport> {
    let manifest = load_manifest(manifest_path)?;
    let model = ml::load_model(opts.no_ml)?;
    let manifest_name = manifest_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("manifest.json")
        .to_string();

    let results: Vec<Result<BoardResult>> = if opts.no_ml {
        parallel_run(&manifest, opts)
    } else {
        manifest
            .boards
            .iter()
            .map(|entry| {
                run_board(
                    entry,
                    &manifest,
                    opts,
                    model.as_ref().map(|m| m as &dyn ml::DensityModel),
                )
            })
            .collect()
    };
    let boards = results.into_iter().collect::<Result<Vec<_>>>()?;

    let summary = summarise(&boards);
    Ok(SuiteReport {
        header: Header {
            commit: opts.commit.clone(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            manifest: manifest_name,
            manifest_path: manifest_path.display().to_string(),
            timeout_ms: opts.timeout_ms,
            retry_budget_ms: opts.retry_budget_ms,
            grid_mm: router::GRID_MM,
            track_mm: router::TRACK_MM,
            clearance_mm: router::CLEARANCE_MM,
            command: opts.command.clone(),
        },
        boards,
        summary,
    })
}

fn parallel_run(manifest: &Manifest, opts: &SuiteOptions) -> Vec<Result<BoardResult>> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(4);
    if workers <= 1 || manifest.boards.len() <= 1 {
        return manifest
            .boards
            .iter()
            .map(|entry| run_board(entry, manifest, opts, None))
            .collect();
    }

    let next = AtomicUsize::new(0);
    let slots: Mutex<Vec<Option<Result<BoardResult>>>> =
        Mutex::new((0..manifest.boards.len()).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= manifest.boards.len() {
                    break;
                }
                let result = run_board(&manifest.boards[index], manifest, opts, None);
                slots.lock().unwrap()[index] = Some(result);
            });
        }
    });
    slots
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|slot| slot.expect("every board index is run"))
        .collect()
}

fn run_board(
    entry: &ManifestBoard,
    manifest: &Manifest,
    opts: &SuiteOptions,
    model: Option<&dyn ml::DensityModel>,
) -> Result<BoardResult> {
    let path = board_path(&manifest.board_root, &entry.name);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        Error::msg(format!(
            "cannot read {}: {e}; fetch boards with sinter/src/fetch_boards.py and put them under sinter/boards/",
            path.display()
        ))
    })?;
    let mut forms = sexp::parse(&text)
        .map_err(|e| Error::msg(format!("cannot parse {}: {e}", path.display())))?;
    let mut board = model::parse_board(&forms)
        .map_err(|e| Error::msg(format!("cannot parse {}: {e}", path.display())))?;

    let route_opts = RouteOptions {
        layers: opts.layers,
        no_ml: opts.no_ml,
        timeout_ms: opts.timeout_ms,
        retry_budget_ms: opts.retry_budget_ms,
        ..Default::default()
    };
    let existing_segments = board.segments.len();
    let existing_vias = board.vias.len();
    let started = Instant::now();
    let report = router::route(&mut board, &route_opts, model)?;
    let runtime_ms = started.elapsed().as_millis() as u64;

    let drc = if opts.gate {
        for seg in board.segments.iter().skip(existing_segments) {
            write::append_segment(&mut forms, seg)?;
        }
        for via in board.vias.iter().skip(existing_vias) {
            write::append_via(&mut forms, via)?;
        }
        write::apply_netclasses(&mut forms, &board)?;
        let safe_name = entry.name.replace(['/', '\\'], "_");
        let tmp = std::env::temp_dir().join(format!(
            "ferrite-gate-{}-{}-{safe_name}.kicad_pcb",
            std::process::id(),
            BOARD_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::write(&tmp, sexp::to_string(&forms))?;
        let gate_report = gate::run_drc(&tmp);
        let _ = std::fs::remove_file(&tmp);
        let gate_report = gate_report?;
        Some(BoardDrc {
            unconnected_items: gate_report.unconnected_items,
            drc_errors: gate_report.drc_errors,
            shorting_items: gate_report.shorting_items,
            clearance_violations: gate_report.clearance_violations,
        })
    } else {
        None
    };

    Ok(BoardResult {
        name: entry.name.clone(),
        class: entry.class.clone(),
        fully_routed: report.unrouted.is_empty(),
        routed: report.routed,
        unrouted_nets: report.unrouted.iter().map(|u| u.net.clone()).collect(),
        wirelength_mm: report.wirelength_mm,
        vias: report.vias,
        plane_vias: report.plane_vias,
        runtime_ms,
        timed_out: report.timed_out,
        passes: report.passes,
        rips: report.rips,
        attempts: report.attempts,
        drc,
    })
}

/// Aggregate board results. A board with no routable nets is fully routed.
pub fn summarise(boards: &[BoardResult]) -> Summary {
    let mut summary = Summary {
        boards: boards.len(),
        ..Default::default()
    };
    let mut runtimes: Vec<u64> = boards.iter().map(|b| b.runtime_ms).collect();
    runtimes.sort_unstable();

    for board in boards {
        summary.unrouted_nets += board.unrouted_nets.len();
        summary.wirelength_mm += board.wirelength_mm;
        if board.timed_out {
            summary.timed_out += 1;
        }
        if board.fully_routed {
            summary.fully_routed += 1;
        } else {
            summary.partial += 1;
        }
        let class = summary.by_class.entry(board.class.clone()).or_default();
        class.boards += 1;
        class.unrouted_nets += board.unrouted_nets.len();
        if board.fully_routed {
            class.fully_routed += 1;
        }
    }

    if !runtimes.is_empty() {
        let n = runtimes.len();
        summary.runtime_median_ms = runtimes[(n - 1) / 2];
        let p90 = ((0.9 * n as f64).ceil() as usize).saturating_sub(1);
        summary.runtime_p90_ms = runtimes[p90.min(n - 1)];
        summary.runtime_max_ms = runtimes[n - 1];
    }
    summary
}

/// Compare a run against a baseline. Empty means the gate passes.
pub fn compare(current: &SuiteReport, baseline: &SuiteReport) -> Vec<String> {
    let mut violations = Vec::new();
    if current.header.manifest != baseline.header.manifest {
        violations.push(format!(
            "manifest mismatch: {} vs baseline {}",
            current.header.manifest, baseline.header.manifest
        ));
    }

    let current_by_name: BTreeMap<&str, &BoardResult> =
        current.boards.iter().map(|b| (b.name.as_str(), b)).collect();
    for old in &baseline.boards {
        let Some(new) = current_by_name.get(old.name.as_str()) else {
            violations.push(format!("board {} disappeared from the run", old.name));
            continue;
        };
        if old.fully_routed && !new.fully_routed {
            violations.push(format!(
                "board {} regressed from fully routed to partial",
                old.name
            ));
        }
        if !old.timed_out && new.timed_out {
            violations.push(format!("board {} regressed to timed out", old.name));
        }
    }

    if current.summary.unrouted_nets > baseline.summary.unrouted_nets {
        violations.push(format!(
            "unrouted nets increased: {} -> {}",
            baseline.summary.unrouted_nets, current.summary.unrouted_nets
        ));
    }
    if baseline.summary.runtime_p90_ms > 0 {
        let ceiling = baseline.summary.runtime_p90_ms as f64 * 1.5;
        if current.summary.runtime_p90_ms as f64 > ceiling {
            violations.push(format!(
                "p90 runtime {:.0} ms exceeds 1.5x baseline {:.0} ms",
                current.summary.runtime_p90_ms, baseline.summary.runtime_p90_ms
            ));
        }
    }
    violations
}
