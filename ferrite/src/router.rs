//! Octilinear pathfinder routing with negotiated rip-up and recovery hooks.
//!
//! The router is deliberately honest: nets it cannot complete are reported with
//! the board coordinate where it got stuck, so the agent can rip up, nudge
//! placement, or swap pins instead of hand-editing copper.

use std::cmp::Ordering;
use std::time::Instant;
use std::collections::{BinaryHeap, HashMap, HashSet};

use crate::error::{Error, Result};
use crate::ml::DensityModel;
use crate::pcb::model::{rotate, Board, Pad, Rect, Segment, Via};

/// Routing grid pitch. Resolutions finer than this blow up memory on big boards.
pub const GRID_MM: f64 = 0.1;
/// Track width for generated copper.
pub const TRACK_MM: f64 = 0.2;
/// Clearance used to inflate obstacles.
pub const CLEARANCE_MM: f64 = 0.2;
/// Neck-down track / clearance for nets that touch fine-pitch footprints.
/// Matches the "Fine" netclass emitted by `compile`.
pub const FINE_TRACK_MM: f64 = 0.15;
pub const FINE_CLEARANCE_MM: f64 = 0.15;
/// Via size / drill for generated vias. Kept at or above KiCad's default
/// minimum of 0.5 mm diameter / 0.3 mm drill so DRC never flags them.
pub const VIA_MM: f64 = 0.5;
pub const VIA_DRILL_MM: f64 = 0.3;
/// Plane fanout via size / drill (4-layer boards).
pub const PLANE_VIA_MM: f64 = 0.5;
pub const PLANE_VIA_DRILL_MM: f64 = 0.3;
/// Maximum negotiated-rip-up iterations.
pub const MAX_ITERS: usize = 15;
/// Copper must stay at least this far inside Edge.Cuts.
pub const EDGE_CLEARANCE_MM: f64 = 0.3;
/// KiCad's board-setup hole clearance: copper to the edge of a drill, measured
/// from the drill wall. Larger than the default trace clearance, and the rule
/// that governs drill-only (no-net) pads.
pub const HOLE_CLEARANCE_MM: f64 = 0.25;

/// Track width for a net.
fn track_width(net_id: i32, fine: &HashSet<i32>) -> f64 {
    if fine.contains(&net_id) {
        FINE_TRACK_MM
    } else {
        TRACK_MM
    }
}

/// Clearance between two nets. Fine-vs-Fine uses the documented 0.15 mm
/// neck-down; every other pair keeps the 0.2 mm hobbyist rule. This mirrors
/// KiCad's "max of the two netclass clearances" resolution.
fn clearance_between(a: i32, b: i32, fine: &HashSet<i32>) -> f64 {
    if fine.contains(&a) && fine.contains(&b) {
        FINE_CLEARANCE_MM
    } else {
        CLEARANCE_MM
    }
}

/// Keep-out around a foreign track's centreline for a new track on `net_id`.
fn track_keepout(net_id: i32, foreign_net: i32, foreign_width: f64, fine: &HashSet<i32>) -> f64 {
    clearance_between(net_id, foreign_net, fine) + track_width(net_id, fine) / 2.0 + foreign_width / 2.0
}

/// Keep-out around a foreign pad's copper edge for a new track on `net_id`.
fn pad_keepout(net_id: i32, foreign_net: i32, drilled: bool, fine: &HashSet<i32>) -> f64 {
    // A little extra around drill-only (no-net) pads: the grid can round a
    // track centreline to within half a cell of the true keep-out, and KiCad's
    // hole clearance is measured from the drill edge.
    let margin = if foreign_net == 0 { 0.02 } else { 0.0 };
    drill_clearance(net_id, foreign_net, drilled, fine) + track_width(net_id, fine) / 2.0 + margin
}

/// Clearance to a foreign pad, taking KiCad's hole rule into account.
///
/// A pad with a drill and no net is drill-only in practice (the NPTH switch and
/// connector holes `ferrite new` emits). KiCad checks copper against those with
/// the board's hole clearance, measured from the drill wall, which is coarser
/// than the trace clearance, so the larger of the two wins. A copper pad with
/// no net (an unconnected connector pin) keeps ordinary trace clearance. Using trace clearance alone leaves tracks a few
/// hundredths of a millimetre too close and DRC fails on a board that routed
/// with no unrouted nets.
fn drill_clearance(net_id: i32, foreign_net: i32, drilled: bool, fine: &HashSet<i32>) -> f64 {
    let trace = clearance_between(net_id, foreign_net, fine);
    if drilled && foreign_net == 0 {
        trace.max(HOLE_CLEARANCE_MM)
    } else {
        trace
    }
}

/// Keep-out around a foreign via's centre for a new track on `net_id`.
fn track_to_via_keepout(net_id: i32, foreign_net: i32, foreign_size: f64, fine: &HashSet<i32>) -> f64 {
    clearance_between(net_id, foreign_net, fine)
        + track_width(net_id, fine) / 2.0
        + foreign_size / 2.0
}

/// Keep-out around a foreign track's centreline for a new via on `net_id`.
fn via_to_track_keepout(net_id: i32, foreign_net: i32, foreign_width: f64, fine: &HashSet<i32>) -> f64 {
    clearance_between(net_id, foreign_net, fine) + VIA_MM / 2.0 + foreign_width / 2.0
}

/// Keep-out around a foreign pad's edge for a new via on `net_id`.
fn via_pad_keepout(net_id: i32, foreign_net: i32, drilled: bool, fine: &HashSet<i32>) -> f64 {
    let margin = if foreign_net == 0 { 0.02 } else { 0.0 };
    drill_clearance(net_id, foreign_net, drilled, fine) + VIA_MM / 2.0 + margin
}

/// Centre-to-centre keep-out between a new via and a foreign via.
fn via_via_keepout(net_id: i32, foreign_net: i32, foreign_size: f64, fine: &HashSet<i32>) -> f64 {
    clearance_between(net_id, foreign_net, fine) + VIA_MM / 2.0 + foreign_size / 2.0
}

/// A* search state: cell x, cell y, layer index, incoming heading (8 = none).
type GridKey = (i32, i32, u8, u8);

/// One net's routing work: name, net id, and every pad position on it.
type NetJob = (String, i32, Vec<(f64, f64)>);

/// A routed path with the two pad centres it must reach.
type RoutedPath = (Path, (f64, f64), (f64, f64));
/// Every path for one net.
type RoutedPaths = Vec<RoutedPath>;

const BEND_COST: f64 = 0.2;
/// Most nets one retry pass may rip; rerouting a whole neighbourhood is slow
/// and rarely helps.
const MAX_RIP_NETS: usize = 2;
const VIA_COST: f64 = 20.0;
const MAX_CELLS: usize = 6_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layers {
    #[default]
    Two,
    Four,
}

#[derive(Debug, Clone)]
pub struct RouteOptions {
    pub layers: Layers,
    /// Add copper for the requested nets on top of existing routing.
    pub incremental: bool,
    /// Restrict work to this net name.
    pub only_net: Option<String>,
    pub no_ml: bool,
    /// Blend factor for the density prior in the A* cost.
    pub alpha: f64,
    /// Maximum A* states expanded for one connection before giving up.
    pub search_cap: usize,
    /// Maximum routing passes including the first.
    pub max_passes: usize,
    /// Hard per-board wall clock, checked between passes.
    pub timeout_ms: u64,
    /// Extra time allowed for retry passes; 0 disables retries.
    pub retry_budget_ms: u64,
    /// How far around a failed cell to rip copper, in millimetres.
    pub rip_radius_mm: f64,
    /// Cost added per cell used in the previous pass.
    pub congestion_weight: f64,
}

impl Default for RouteOptions {
    fn default() -> Self {
        Self {
            layers: Layers::Two,
            incremental: false,
            only_net: None,
            no_ml: false,
            alpha: 0.2,
            search_cap: 5_000_000,
            max_passes: 3,
            timeout_ms: 120_000,
            retry_budget_ms: 30_000,
            rip_radius_mm: 1.5,
            congestion_weight: 0.5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FailureKind {
    StartBlocked,
    GoalBlocked,
    Exhausted,
    SearchCap,
}

impl FailureKind {
    pub fn label(self) -> &'static str {
        match self {
            FailureKind::StartBlocked => "start-blocked",
            FailureKind::GoalBlocked => "goal-blocked",
            FailureKind::Exhausted => "exhausted",
            FailureKind::SearchCap => "search-cap",
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NetAttempt {
    pub net: String,
    pub order: usize,
    pub routed: bool,
    pub failure: Option<FailureKind>,
    pub expanded: usize,
    pub closest_h: f64,
}

#[derive(Debug, Clone)]
pub struct UnroutedNet {
    pub net: String,
    /// Board coordinate (mm) of the cell the pathfinder could not get past.
    pub bottleneck: (f64, f64),
    pub failure: FailureKind,
    pub closest_h: f64,
}

#[derive(Debug, Clone, Default)]
pub struct RouteReport {
    pub routed: usize,
    pub unrouted: Vec<UnroutedNet>,
    pub vias: usize,
    pub plane_vias: usize,
    pub wirelength_mm: f64,
    pub attempts: Vec<NetAttempt>,
    pub passes: usize,
    pub rips: usize,
    pub timed_out: bool,
}

impl RouteReport {
    pub fn pass(&self) -> bool {
        self.unrouted.is_empty()
    }
}

/// True when a pad has copper on some layer. Paste/mask-only pads are
/// apertures, not obstacles.
fn pad_has_copper(pad: &Pad) -> bool {
    pad.layers
        .iter()
        .any(|l| l.as_str() == "*.Cu" || l.ends_with(".Cu"))
}

/// Route in stages: tie GND to the plane, then route one net at a time in
/// priority order (long buses first), then a catch-all pass. Each call sees the
/// copper committed by the previous one, which avoids the single-pass ordering
/// trap where a local net blocks a bus.
pub fn route_staged(
    board: &mut Board,
    opts: &RouteOptions,
    model: Option<&dyn DensityModel>,
) -> Result<RouteReport> {
    let mut step = opts.clone();
    let mut total = RouteReport::default();

    step.incremental = false;
    step.only_net = Some("GND".to_string());
    merge_report(&mut total, route(board, &step, model)?);

    step.incremental = true;
    for net in STAGED_ORDER {
        step.only_net = Some((*net).to_string());
        merge_report(&mut total, route(board, &step, model)?);
    }
    step.only_net = None;
    merge_report(&mut total, route(board, &step, model)?);
    Ok(total)
}

fn merge_report(total: &mut RouteReport, next: RouteReport) {
    total.routed += next.routed;
    total.vias += next.vias;
    total.plane_vias += next.plane_vias;
    total.wirelength_mm += next.wirelength_mm;
    total.passes = total.passes.max(next.passes);
    total.rips += next.rips;
    total.timed_out |= next.timed_out;
    total.unrouted.extend(next.unrouted);
    total.attempts.extend(next.attempts);
}

/// Merge same-net vias that landed within a fraction of a millimetre of each
/// other (an endpoint via beside a path via), which KiCad reports as
/// co-located holes.
fn dedupe_vias(board: &mut Board) {
    let mut kept: Vec<Via> = Vec::new();
    for via in board.vias.drain(..) {
        let duplicate = kept.iter().any(|k| {
            k.net_id == via.net_id
                && (k.at.0 - via.at.0).powi(2) + (k.at.1 - via.at.1).powi(2) < 0.09
        });
        if !duplicate {
            kept.push(via);
        }
    }
    board.vias = kept;
}

/// Distance from a point to a rectangle (zero when inside).
fn point_rect_distance(p: (f64, f64), rect: Rect) -> f64 {
    let dx = (rect.x - p.0).max(p.0 - (rect.x + rect.w)).max(0.0);
    let dy = (rect.y - p.1).max(p.1 - (rect.y + rect.h)).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

/// Reserve an escape corridor for the finest-pitch pads.
///
/// A 0.4 mm QFN pad is 0.2 mm wide with 0.2 mm between neighbours: no other
/// net may claim its only way out. A short stub along the pad's outward axis,
/// committed before routing, makes every other net see the lane as occupied.
/// Only pads whose narrow side is <= 0.22 mm are fanned out; coarser pads have
/// room, and fanning them all would just add congestion.
fn fanout_fine_pads(
    board: &mut Board,
    grid: &Grid,
    layers: &[&str],
    jobs: &mut [NetJob],
    fine: &HashSet<i32>,
) {
    let mut stubs: Vec<Segment> = Vec::new();
    for job in jobs.iter_mut() {
        let net_id = job.1;
        for p in job.2.iter_mut() {
            let Some((fp_at, fp_rot, pad)) = find_pad(board, *p) else {
                continue;
            };
            if pad.size.0.min(pad.size.1) > 0.22 {
                continue;
            }
            let radial = (p.0 - fp_at.0, p.1 - fp_at.1);
            let axes = [rotate((1.0, 0.0), fp_rot), rotate((0.0, 1.0), fp_rot)];
            let pick = axes
                .iter()
                .max_by(|a, b| {
                    let da = (a.0 * radial.0 + a.1 * radial.1).abs();
                    let db = (b.0 * radial.0 + b.1 * radial.1).abs();
                    da.partial_cmp(&db).unwrap_or(Ordering::Equal)
                })
                .copied()
                .unwrap_or(axes[0]);
            let dot = pick.0 * radial.0 + pick.1 * radial.1;
            let sign = if dot >= 0.0 { 1.0 } else { -1.0 };
            let dir = (pick.0 * sign, pick.1 * sign);
            let reach = pad.size.0.max(pad.size.1) / 2.0 + 0.35;
            let layer = pad
                .layers
                .iter()
                .find(|l| layers.contains(&l.as_str()))
                .map(String::as_str)
                .unwrap_or(layers[0])
                .to_string();

            let mut chosen = None;
            for factor in [1.0, 0.75, 0.5] {
                let raw = (p.0 + dir.0 * reach * factor, p.1 + dir.1 * reach * factor);
                let cell = grid.to_cell(raw);
                if !grid.inside(cell) {
                    continue;
                }
                let end = grid.to_mm(cell);
                if !stub_is_clear(board, &stubs, *p, end, net_id, fine) {
                    continue;
                }
                chosen = Some(end);
                break;
            }
            let Some(end) = chosen else { continue };
            stubs.push(Segment {
                start: *p,
                end,
                width: track_width(net_id, fine),
                layer,
                net_id,
            });
            *p = end;
        }
    }
    board.segments.extend(stubs);
}

fn find_pad(board: &Board, at: (f64, f64)) -> Option<((f64, f64), f64, &Pad)> {
    board.footprints.iter().find_map(|fp| {
        fp.pads
            .iter()
            .find(|p| (p.pos.0 - at.0).abs() < 1e-6 && (p.pos.1 - at.1).abs() < 1e-6)
            .map(|p| (fp.at, fp.rot, p))
    })
}

fn stub_is_clear(
    board: &Board,
    pending: &[Segment],
    start: (f64, f64),
    end: (f64, f64),
    net_id: i32,
    fine: &HashSet<i32>,
) -> bool {
    // 1e-3 mm absorbs floating-point noise between exactly-parallel lanes
    // without allowing a physically meaningful clearance loss.
    const EPS: f64 = 1e-3;
    let steps = 12;
    for step in 0..=steps {
        let t = step as f64 / steps as f64;
        let p = (start.0 + (end.0 - start.0) * t, start.1 + (end.1 - start.1) * t);
        for fp in &board.footprints {
            for pad in &fp.pads {
                if pad.net_id == net_id || !pad_has_copper(pad) {
                    continue;
                }
                if point_rect_distance(p, pad_rect(pad, fp.rot))
                    < pad_keepout(net_id, pad.net_id, pad.drilled, fine) - EPS
                {
                    return false;
                }
            }
        }
        for seg in board.segments.iter().chain(pending.iter()) {
            if seg.net_id == net_id {
                continue;
            }
            if point_segment_distance(p, seg.start, seg.end)
                < track_keepout(net_id, seg.net_id, seg.width, fine) - EPS
            {
                return false;
            }
        }
    }
    true
}

pub fn route(
    board: &mut Board,
    opts: &RouteOptions,
    model: Option<&dyn DensityModel>,
) -> Result<RouteReport> {
    let outline = board
        .outline
        .ok_or_else(|| Error::msg("cannot route a board with no Edge.Cuts outline"))?;

    let grid = Grid::new(outline)?;
    let layers = layer_names(opts.layers);
    let fine = crate::pcb::model::fine_net_ids(board);
    // 4-layer boards carry a solid GND plane on In1.Cu (written by `compile`).
    // GND is not routed: every ground pad is tied to the plane with a via and a
    // short stub, so it never competes with signals for routing channels.
    let plane_nets: HashSet<i32> = board
        .nets
        .iter()
        .filter(|n| is_ground_net(&n.name))
        .map(|n| n.id)
        .collect();
    let vias_before_fanout = board.vias.len();

    // Heatmap, if a model is available.
    let heat: Option<Vec<f32>> = match (model, opts.no_ml) {
        (Some(m), false) => {
            let input = crate::raster::board_to_input(board)?;
            let flat: Vec<f32> = input.as_standard_layout().iter().copied().collect();
            Some(m.predict(&flat)?)
        }
        _ => None,
    };

    // Nets to route, largest first: hard nets get the channels while they exist.
    let mut jobs: Vec<NetJob> = Vec::new();
    for net in &board.nets {
        if net.id == 0 || net.name.is_empty() {
            continue;
        }
        if let Some(only) = &opts.only_net {
            if &net.name != only {
                continue;
            }
        }
        let points: Vec<(f64, f64)> = board
            .footprints
            .iter()
            .flat_map(|fp| fp.pads.iter())
            .filter(|p| p.net_id == net.id)
            .map(|p| p.pos)
            .collect();
        if points.len() < 2 {
            continue;
        }
        jobs.push((net.name.clone(), net.id, points));
    }
    jobs.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then(a.0.cmp(&b.0)));

    if opts.incremental {
        // Only nets that are not already connected get touched.
        jobs.retain(|(_, net_id, _)| !already_connected(board, *net_id));
    }

    // Reserve fine-pitch pad escapes before any net claims them. The stubs are
    // not rippable: a retry must not free a pad's only way out.
    if !opts.incremental {
        fanout_fine_pads(board, &grid, &layers, &mut jobs, &fine);
    }
    let plane_vias = if opts.layers == Layers::Four {
        fan_out_planes(board, &grid, &layers, &fine, &jobs, &plane_nets);
        jobs.retain(|(_, id, _)| !plane_nets.contains(id));
        board.vias.len() - vias_before_fanout
    } else {
        0
    };
    // Only copper added by this call may be ripped.
    let orig_segments = board.segments.len();
    let orig_vias = board.vias.len();

    let started = Instant::now();
    let mut states: Vec<Option<JobState>> = vec![None; jobs.len()];
    let all: HashSet<i32> = jobs.iter().map(|j| j.1).collect();
    route_jobs(
        board, &grid, &layers, &fine, heat.as_deref(), opts, &jobs, &all, &mut states, None,
    )?;
    let mut passes = 1usize;
    let mut rips = 0usize;
    let mut timed_out = false;

    // Bounded rip-up/retry. Each pass frees the copper around one lost net's
    // closest reachable cell, routes that net first, then re-routes the nets
    // that were ripped with a congestion penalty on their old cells.
    let retry_started = Instant::now();
    loop {
        if passes >= opts.max_passes || opts.retry_budget_ms == 0 {
            break;
        }
        if started.elapsed().as_millis() as u64 >= opts.timeout_ms {
            timed_out = true;
            break;
        }
        if retry_started.elapsed().as_millis() as u64 >= opts.retry_budget_ms {
            break;
        }
        let failed_before = states
            .iter()
            .filter(|s| matches!(s, Some(JobState::Failed { .. })))
            .count();
        if failed_before == 0 {
            break;
        }
        // Hardest first: a search that barely moved first, then more pins,
        // then name, so the order is total and deterministic.
        let mut candidates: Vec<usize> = (0..jobs.len())
            .filter(|i| matches!(states[*i], Some(JobState::Failed { .. })))
            .collect();
        candidates.sort_by(|a, b| {
            let ea = match &states[*a] {
                Some(JobState::Failed { expanded, .. }) => *expanded,
                _ => 0,
            };
            let eb = match &states[*b] {
                Some(JobState::Failed { expanded, .. }) => *expanded,
                _ => 0,
            };
            ea.cmp(&eb)
                .then(jobs[*b].2.len().cmp(&jobs[*a].2.len()))
                .then(jobs[*a].0.cmp(&jobs[*b].0))
        });
        let index = candidates[0];
        let Some(JobState::Failed { closest_cell, .. }) = states[index].clone() else {
            break;
        };

        let snapshot_board = board.clone();
        let snapshot_states = states.clone();
        let usage = grid.usage(board, orig_segments, orig_vias, &layers);
        let centre = grid.to_mm(closest_cell);
        let ripped = grid.rip_near(
            board,
            orig_segments,
            orig_vias,
            centre,
            opts.rip_radius_mm,
            jobs[index].1,
        );

        let mut retry = HashSet::new();
        retry.insert(jobs[index].1);
        route_jobs(
            board, &grid, &layers, &fine, heat.as_deref(), opts, &jobs, &retry, &mut states,
            Some(&usage),
        )?;
        let ripped_set: HashSet<i32> = ripped.iter().copied().collect();
        if !ripped_set.is_empty() {
            route_jobs(
                board, &grid, &layers, &fine, heat.as_deref(), opts, &jobs, &ripped_set, &mut states,
                Some(&usage),
            )?;
        }
        passes += 1;
        rips += ripped.len();

        let failed_after = states
            .iter()
            .filter(|s| matches!(s, Some(JobState::Failed { .. })))
            .count();
        if failed_after >= failed_before {
            board.segments.truncate(orig_segments);
            board.vias.truncate(orig_vias);
            *board = snapshot_board;
            states = snapshot_states;
            break;
        }
    }

    dedupe_vias(board);

    // Assemble the report from the final board state.
    let mut report = RouteReport {
        plane_vias,
        passes,
        rips,
        timed_out,
        ..Default::default()
    };
    for (index, (name, net_id, _)) in jobs.iter().enumerate() {
        match states[index].take() {
            Some(JobState::Routed { expanded, .. }) => {
                report.routed += 1;
                report.attempts.push(NetAttempt {
                    net: name.clone(),
                    order: index,
                    routed: true,
                    failure: None,
                    expanded,
                    closest_h: 0.0,
                });
            }
            Some(JobState::Failed {
                bottleneck,
                failure,
                closest_h,
                expanded,
                ..
            }) => {
                report.unrouted.push(UnroutedNet {
                    net: name.clone(),
                    bottleneck,
                    failure,
                    closest_h,
                });
                report.attempts.push(NetAttempt {
                    net: name.clone(),
                    order: index,
                    routed: false,
                    failure: Some(failure),
                    expanded,
                    closest_h,
                });
            }
            None => {}
        }
        let _ = net_id;
    }
    report.vias = board.vias.len().saturating_sub(orig_vias);
    report.wirelength_mm = board.segments[orig_segments..]
        .iter()
        .map(|s| ((s.end.0 - s.start.0).powi(2) + (s.end.1 - s.start.1).powi(2)).sqrt())
        .sum();

    Ok(report)
}

#[derive(Debug, Clone)]
enum JobState {
    Routed {
        paths: RoutedPaths,
        expanded: usize,
    },
    Failed {
        bottleneck: (f64, f64),
        closest_cell: (i32, i32),
        failure: FailureKind,
        closest_h: f64,
        expanded: usize,
    },
}

/// Paint the board's existing copper and pads into a fresh obstacle set.
///
/// `exclude_net` is the net currently being routed: its own pads and copper are
/// legal to touch. Building the set from scratch per net (rather than removing
/// one net's geometry from a shared set) matters at fine pitch, where a pad's
/// inflated keep-out overlaps its neighbour's: unpainting would erase the
/// neighbour's keep-out too.
fn build_blocked(
    board: &Board,
    grid: &Grid,
    layers: &[&str],
    net_id: i32,
    fine: &HashSet<i32>,
) -> HashSet<(i32, i32, u8)> {
    let keep = |foreign: i32| foreign != net_id;
    let mut blocked = HashSet::new();
    for seg in board.segments.iter().filter(|s| keep(s.net_id)) {
        let layer_index = layers.iter().position(|l| *l == seg.layer).unwrap_or(0) as u8;
        grid.paint_segment(
            &mut blocked,
            seg.start,
            seg.end,
            layer_index,
            track_keepout(net_id, seg.net_id, seg.width, fine),
        );
    }
    for fp in &board.footprints {
        for pad in fp.pads.iter().filter(|p| keep(p.net_id)) {
            grid.paint_rect(
                &mut blocked,
                pad_rect(pad, fp.rot),
                &pad_layer_indices(pad, layers),
                pad_keepout(net_id, pad.net_id, pad.drilled, fine),
            );
        }
    }
    // Vias are through-hole: block every routed layer around their copper.
    let copper_layers: Vec<u8> = (0..layers.len() as u8).collect();
    for via in board.vias.iter().filter(|v| keep(v.net_id)) {
        grid.paint_rect(
            &mut blocked,
            Rect { x: via.at.0, y: via.at.1, w: 0.0, h: 0.0 },
            &copper_layers,
            track_to_via_keepout(net_id, via.net_id, via.size, fine),
        );
    }
    for keepout in &board.keepouts {
        if !keepout.tracks {
            continue;
        }
        if let Some(layer_index) = layers.iter().position(|l| *l == keepout.layer) {
            grid.paint_polygon(&mut blocked, &keepout.points, layer_index as u8);
        }
    }
    blocked
}

/// Cells where a new via on `net_id` would violate clearance to foreign copper.
///
/// A via is bigger than a track, so a cell that is legal for a track may be
/// illegal for a layer change. Kept separate from `build_blocked` so A* can
/// allow tracks through a cell while forbidding a via there.
fn build_via_blocked(
    board: &Board,
    grid: &Grid,
    net_id: i32,
    fine: &HashSet<i32>,
) -> HashSet<(i32, i32)> {
    let mut blocked = HashSet::new();
    for fp in &board.footprints {
        for pad in &fp.pads {
            if pad.net_id == net_id || !pad_has_copper(pad) {
                continue;
            }
            grid.paint_rect_cells(
                &mut blocked,
                pad_rect(pad, fp.rot),
                via_pad_keepout(net_id, pad.net_id, pad.drilled, fine),
            );
        }
    }
    for seg in &board.segments {
        if seg.net_id == net_id {
            continue;
        }
        grid.paint_segment_cells(
            &mut blocked,
            seg.start,
            seg.end,
            via_to_track_keepout(net_id, seg.net_id, seg.width, fine),
        );
    }
    for via in &board.vias {
        if via.net_id == net_id {
            continue;
        }
        grid.paint_rect_cells(
            &mut blocked,
            Rect { x: via.at.0, y: via.at.1, w: 0.0, h: 0.0 },
            via_via_keepout(net_id, via.net_id, via.size, fine),
        );
    }
    blocked
}

fn commit_paths(
    board: &mut Board,
    grid: &Grid,
    layers: &[&str],
    net_id: i32,
    paths: &[RoutedPath],
    fine: &HashSet<i32>,
) {
    let width = track_width(net_id, fine);
    for (path, from, to) in paths {
        let (mut segs, mut vias, mut length) =
            path_to_copper(path, net_id, layers, grid.origin, width);
        let first = path.points.first().copied();
        let last = path.points.last().copied();
        let start_layer = endpoint_layer(board, layers, net_id, *from, first.map_or(0, |p| p.2));
        let goal_layer = endpoint_layer(board, layers, net_id, *to, last.map_or(0, |p| p.2));

        // The path may arrive on a different layer than the pad or fanout stub.
        // Add the missing via so the connection is real copper, not a ratsnest.
        // The exact arrival cell can be too tight for a 0.5 mm via (the end of a
        // fine-pitch escape stub, for example), so step to a legal neighbour and
        // bridge back to it on both layers.
        if let Some(first) = first {
            if first.2 != start_layer {
                let at = grid.to_mm((first.0, first.1));
                if let Some(site) = endpoint_via_site(
                    board,
                    grid,
                    layers,
                    net_id,
                    at,
                    first.2,
                    start_layer,
                    fine,
                ) {
                    push_unique_via(&mut vias, site, net_id);
                    stub(
                        &mut segs,
                        at,
                        site,
                        layers[first.2 as usize],
                        net_id,
                        width,
                        &mut length,
                    );
                    stub(
                        &mut segs,
                        at,
                        site,
                        layers[start_layer as usize],
                        net_id,
                        width,
                        &mut length,
                    );
                }
            }
        }
        if let Some(last) = last {
            if last.2 != goal_layer {
                let at = grid.to_mm((last.0, last.1));
                if let Some(site) = endpoint_via_site(
                    board,
                    grid,
                    layers,
                    net_id,
                    at,
                    last.2,
                    goal_layer,
                    fine,
                ) {
                    push_unique_via(&mut vias, site, net_id);
                    stub(
                        &mut segs,
                        at,
                        site,
                        layers[last.2 as usize],
                        net_id,
                        width,
                        &mut length,
                    );
                    stub(
                        &mut segs,
                        at,
                        site,
                        layers[goal_layer as usize],
                        net_id,
                        width,
                        &mut length,
                    );
                }
            }
        }

        // Bridge a clamped endpoint back to the real pad centre.
        if let (Some(first), Some(last)) = (first, last) {
            if grid.to_cell(*from) != (first.0, first.1) {
                stub(
                    &mut segs,
                    *from,
                    grid.to_mm((first.0, first.1)),
                    layers[start_layer as usize],
                    net_id,
                    width,
                    &mut length,
                );
            }
            if grid.to_cell(*to) != (last.0, last.1) {
                stub(
                    &mut segs,
                    grid.to_mm((last.0, last.1)),
                    *to,
                    layers[goal_layer as usize],
                    net_id,
                    width,
                    &mut length,
                );
            }
        }
        board.segments.extend(segs);
        board.vias.extend(vias);
    }
}

fn endpoint_via_fits(
    board: &Board,
    net_id: i32,
    at: (f64, f64),
    fine: &HashSet<i32>,
) -> bool {
    const EPS: f64 = 1e-3;
    for fp in &board.footprints {
        for pad in &fp.pads {
            if pad.net_id == net_id || !pad_has_copper(pad) {
                continue;
            }
            if point_rect_distance(at, pad_rect(pad, fp.rot))
                < via_pad_keepout(net_id, pad.net_id, pad.drilled, fine) - EPS
            {
                return false;
            }
        }
    }
    for seg in &board.segments {
        if seg.net_id == net_id {
            continue;
        }
        if point_segment_distance(at, seg.start, seg.end)
            < via_to_track_keepout(net_id, seg.net_id, seg.width, fine) - EPS
        {
            return false;
        }
    }
    for via in &board.vias {
        if via.net_id == net_id {
            continue;
        }
        let d = ((via.at.0 - at.0).powi(2) + (via.at.1 - at.1).powi(2)).sqrt();
        if d < via_via_keepout(net_id, via.net_id, via.size, fine) - EPS {
            return false;
        }
    }
    true
}

/// A legal site for the via that joins a path's arrival layer to the pad's
/// layer near a routing endpoint.
///
/// `at` is the grid cell where the path surfaced. The exact cell can be too
/// tight for a 0.5 mm via: at the end of a fine-pitch escape stub the next
/// pad's keep-out reaches into it. Search the routing grid outward for the
/// nearest cell that hosts the via and short tracks back to `at` on both the
/// arrival and target layers.
#[allow(clippy::too_many_arguments)]
fn endpoint_via_site(
    board: &Board,
    grid: &Grid,
    layers: &[&str],
    net_id: i32,
    at: (f64, f64),
    arrival_layer: u8,
    target_layer: u8,
    fine: &HashSet<i32>,
) -> Option<(f64, f64)> {
    const MAX_RADIUS: i32 = 30;
    let base = grid.to_cell(at);
    for radius in 0..=MAX_RADIUS {
        let mut ring: Vec<(i64, i32, i32, (i32, i32))> = Vec::new();
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if radius > 0 && dx.abs() != radius && dy.abs() != radius {
                    continue;
                }
                let cell = (base.0 + dx, base.1 + dy);
                if !grid.inside(cell) {
                    continue;
                }
                ring.push(((dx * dx + dy * dy) as i64, dx, dy, cell));
            }
        }
        ring.sort();
        for (_, _, _, cell) in ring {
            let site = grid.to_mm(cell);
            if !endpoint_via_fits(board, net_id, site, fine) {
                continue;
            }
            if !track_on_layer_is_clear(board, net_id, at, site, layers, arrival_layer, fine) {
                continue;
            }
            if arrival_layer != target_layer
                && !track_on_layer_is_clear(board, net_id, at, site, layers, target_layer, fine)
            {
                continue;
            }
            return Some(site);
        }
    }
    None
}

/// True when a track on one copper layer runs clear of every foreign pad,
/// track and via. Unlike `stub_is_clear`, pads on other layers are ignored.
fn track_on_layer_is_clear(
    board: &Board,
    net_id: i32,
    from: (f64, f64),
    to: (f64, f64),
    layers: &[&str],
    layer_index: u8,
    fine: &HashSet<i32>,
) -> bool {
    // 1e-3 mm absorbs floating-point noise between exactly-parallel lanes
    // without allowing a physically meaningful clearance loss.
    const EPS: f64 = 1e-3;
    let layer = layers[layer_index as usize];
    let length = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
    let steps = ((length / (GRID_MM / 2.0)).ceil() as usize).clamp(8, 200);
    for step in 0..=steps {
        let t = step as f64 / steps as f64;
        let p = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        for fp in &board.footprints {
            for pad in &fp.pads {
                if pad.net_id == net_id
                    || !pad_has_copper(pad)
                    || !pad_layer_indices(pad, layers).contains(&layer_index)
                {
                    continue;
                }
                if point_rect_distance(p, pad_rect(pad, fp.rot))
                    < pad_keepout(net_id, pad.net_id, pad.drilled, fine) - EPS
                {
                    return false;
                }
            }
        }
        for seg in &board.segments {
            if seg.net_id == net_id || seg.layer != layer {
                continue;
            }
            if point_segment_distance(p, seg.start, seg.end)
                < track_keepout(net_id, seg.net_id, seg.width, fine) - EPS
            {
                return false;
            }
        }
        for via in &board.vias {
            if via.net_id == net_id {
                continue;
            }
            let d = ((via.at.0 - p.0).powi(2) + (via.at.1 - p.1).powi(2)).sqrt();
            if d < track_to_via_keepout(net_id, via.net_id, via.size, fine) - EPS {
                return false;
            }
        }
    }
    true
}

fn push_unique_via(vias: &mut Vec<Via>, at: (f64, f64), net_id: i32) {
    if vias
        .iter()
        .any(|v| v.net_id == net_id && (v.at.0 - at.0).abs() < 1e-6 && (v.at.1 - at.1).abs() < 1e-6)
    {
        return;
    }
    vias.push(Via {
        at,
        size: VIA_MM,
        drill: VIA_DRILL_MM,
        net_id,
    });
}

/// Copper layer index at a routing endpoint: the layer of a same-net fanout
/// stub or pad there. Falls back to the path's own layer.
fn endpoint_layer(
    board: &Board,
    layers: &[&str],
    net_id: i32,
    at: (f64, f64),
    fallback: u8,
) -> u8 {
    let same = |p: (f64, f64)| (p.0 - at.0).abs() < 1e-6 && (p.1 - at.1).abs() < 1e-6;
    for seg in board.segments.iter().filter(|s| s.net_id == net_id) {
        if same(seg.start) || same(seg.end) {
            if let Some(index) = layers.iter().position(|l| *l == seg.layer) {
                return index as u8;
            }
        }
    }
    for fp in &board.footprints {
        for pad in fp.pads.iter().filter(|p| p.net_id == net_id) {
            if same(pad.pos) {
                for layer in &pad.layers {
                    if let Some(index) = layers.iter().position(|l| *l == layer) {
                        return index as u8;
                    }
                }
            }
        }
    }
    fallback
}

/// Every copper layer a routing endpoint accepts: the layer of a same-net
/// fanout stub there, or every layer a pad occupies. Empty means the router
/// may arrive on any layer (the point has no pad or stub to join).
fn endpoint_layers(board: &Board, layers: &[&str], net_id: i32, at: (f64, f64)) -> Vec<u8> {
    let same = |p: (f64, f64)| (p.0 - at.0).abs() < 1e-6 && (p.1 - at.1).abs() < 1e-6;
    for seg in board.segments.iter().filter(|s| s.net_id == net_id) {
        if same(seg.start) || same(seg.end) {
            if let Some(index) = layers.iter().position(|l| *l == seg.layer) {
                return vec![index as u8];
            }
        }
    }
    for fp in &board.footprints {
        for pad in fp.pads.iter().filter(|p| p.net_id == net_id) {
            if same(pad.pos) {
                return pad_layer_indices(pad, layers);
            }
        }
    }
    Vec::new()
}

#[allow(clippy::too_many_arguments)]
fn route_jobs(
    board: &mut Board,
    grid: &Grid,
    layers: &[&str],
    fine: &HashSet<i32>,
    heat: Option<&[f32]>,
    opts: &RouteOptions,
    jobs: &[NetJob],
    selected: &HashSet<i32>,
    states: &mut [Option<JobState>],
    penalty: Option<&[f32]>,
) -> Result<()> {
    for (index, job) in jobs.iter().enumerate() {
        if !selected.contains(&job.1) {
            continue;
        }
        let state = route_job(board, grid, layers, fine, heat, opts, penalty, job)?;
        if let JobState::Routed { paths, .. } = &state {
            commit_paths(board, grid, layers, job.1, paths, fine);
        }
        states[index] = Some(state);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn route_job(
    board: &Board,
    grid: &Grid,
    layers: &[&str],
    fine: &HashSet<i32>,
    heat: Option<&[f32]>,
    opts: &RouteOptions,
    penalty: Option<&[f32]>,
    job: &NetJob,
) -> Result<JobState> {
    let (_, net_id, points) = job;
    let mut net_blocked = build_blocked(board, grid, layers, *net_id, fine);
    // A cell legal for a track may be too small for a 0.5 mm via.
    let via_blocked = build_via_blocked(board, grid, *net_id, fine);

    let tree = mst_edges(points, grid);
    let mut routed_paths: RoutedPaths = Vec::new();
    let mut expanded = 0usize;
    for (a, b) in tree {
        // Start on the pad's own copper layer. Through-hole pads list every
        // layer, so this only changes pads that exist on B.Cu alone.
        let start_layers = endpoint_layers(board, layers, *net_id, a);
        let start_layer = start_layers.first().copied().unwrap_or(0);
        let search = grid.astar(
            a,
            b,
            &net_blocked,
            &via_blocked,
            layers,
            start_layer,
            heat,
            opts.alpha,
            opts.search_cap,
            penalty,
            opts.congestion_weight,
        )?;
        expanded += search.expanded;
        match search.path {
            Some(path) => {
                for (x, y, layer) in &path.points {
                    grid.paint_point(&mut net_blocked, (*x, *y, *layer));
                }
                routed_paths.push((path, a, b));
            }
            None => {
                let start_radius = pad_escape_radius(board, a, *net_id, fine);
                let goal_radius = pad_escape_radius(board, b, *net_id, fine);
                let slack =
                    track_width(*net_id, fine) + clearance_between(*net_id, *net_id, fine) + GRID_MM;
                let failure = classify_failure(&search, start_radius, goal_radius, slack);
                return Ok(JobState::Failed {
                    bottleneck: grid.closest_reach(a, b, &net_blocked, layers),
                    closest_cell: search.closest_cell,
                    failure,
                    closest_h: search.closest_h,
                    expanded,
                });
            }
        }
    }
    Ok(JobState::Routed {
        paths: routed_paths,
        expanded,
    })
}

/// Distance from `p` to the segment `a`-`b`, in millimetres.
fn point_segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let len2 = dx * dx + dy * dy;
    let t = if len2 <= 1e-12 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let x = a.0 + t * dx;
    let y = a.1 + t * dy;
    ((p.0 - x).powi(2) + (p.1 - y).powi(2)).sqrt()
}

/// Add a short copper bridge from a pad to the nearest routable grid cell.
fn stub(
    segs: &mut Vec<Segment>,
    from: (f64, f64),
    to: (f64, f64),
    layer: &str,
    net_id: i32,
    width: f64,
    length: &mut f64,
) {
    let d = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
    if d > 1e-6 {
        segs.push(Segment {
            start: from,
            end: to,
            width,
            layer: layer.to_string(),
            net_id,
        });
        *length += d;
    }
}

fn layer_names(layers: Layers) -> Vec<&'static str> {
    match layers {
        Layers::Two => vec!["F.Cu", "B.Cu"],
        // In1.Cu is the GND plane; signals use the other three layers.
        Layers::Four => vec!["F.Cu", "In2.Cu", "B.Cu"],
    }
}

/// Tie every ground pad to the In1 plane with a via and a short stub.
///
/// Returns the number of vias added. Through-hole pads already carry copper on
/// In1. Pads with a fine-pitch escape stub are tied at the stub tip.
fn fan_out_planes(
    board: &mut Board,
    grid: &Grid,
    layers: &[&str],
    fine: &HashSet<i32>,
    jobs: &[NetJob],
    plane_nets: &HashSet<i32>,
) {
    let mut vias: Vec<Via> = Vec::new();
    let mut segs: Vec<Segment> = Vec::new();
    for (_, net_id, points) in jobs {
        if !plane_nets.contains(net_id) {
            continue;
        }
        for p in points {
            if let Some((_, _, pad)) = find_pad(board, *p) {
                if pad_layer_indices(pad, layers).len() == layers.len() {
                    continue;
                }
            }
            let layer = endpoint_layer(board, layers, *net_id, *p, 0);
            let Some(site) = endpoint_via_site(board, grid, layers, *net_id, *p, layer, layer, fine)
            else {
                continue;
            };
            let duplicate = vias.iter().any(|v| {
                if v.net_id != *net_id {
                    return false;
                }
                let d = ((v.at.0 - site.0).powi(2) + (v.at.1 - site.1).powi(2)).sqrt();
                d < via_via_keepout(*net_id, v.net_id, v.size, fine) - 1e-3
            });
            if duplicate {
                continue;
            }
            vias.push(Via {
                at: site,
                size: PLANE_VIA_MM,
                drill: PLANE_VIA_DRILL_MM,
                net_id: *net_id,
            });
            let width = track_width(*net_id, fine);
            if let Some(seg) = stub_segment(*p, site, layers[layer as usize], *net_id, width) {
                segs.push(seg);
            }
        }
    }
    board.segments.extend(segs);
    board.vias.extend(vias);
}

fn stub_segment(
    from: (f64, f64),
    to: (f64, f64),
    layer: &str,
    net_id: i32,
    width: f64,
) -> Option<Segment> {
    if (to.0 - from.0).abs() < 1e-6 && (to.1 - from.1).abs() < 1e-6 {
        return None;
    }
    Some(Segment {
        start: from,
        end: to,
        width,
        layer: layer.to_string(),
        net_id,
    })
}

/// Priority for staged routing: long buses first, local power last.
const STAGED_ORDER: &[&str] = &[
    "QSPI_CS", "QSPI_SCLK", "QSPI_SD0", "QSPI_SD1", "QSPI_SD2", "QSPI_SD3", "USB_DP",
    "USB_DP_MCU", "USB_DM", "USB_DM_MCU", "XIN", "XOUT", "XOUT_XTAL", "KEY1", "KEY2", "KEY3",
    "LED_A", "RUN", "BOOTSEL", "3V3", "5V", "1V1", "CC1", "CC2",
];


fn is_ground_net(name: &str) -> bool {
    matches!(
        name.trim().trim_start_matches('+').to_ascii_uppercase().as_str(),
        "GND" | "GNDA" | "AGND" | "DGND" | "GNDIO" | "GND_DET"
    )
}

/// Copper-layer indices a pad occupies, in the order of `layers`.
///
/// `*.Cu` and an empty layer list mean every routed layer. Non-copper entries
/// such as `F.Mask` are ignored; a pad listing only non-copper layers falls
/// back to every layer, which is the conservative choice.
pub fn pad_layer_indices(pad: &Pad, layers: &[&str]) -> Vec<u8> {
    let copper: Vec<&String> = pad
        .layers
        .iter()
        .filter(|l| l.as_str() == "*.Cu" || l.ends_with(".Cu"))
        .collect();
    if copper.is_empty()
        || copper
            .iter()
            .any(|l| l.as_str() == "*.Cu" || l.as_str().contains('&'))
    {
        return (0..layers.len() as u8).collect();
    }
    layers
        .iter()
        .enumerate()
        .filter(|(_, name)| copper.iter().any(|l| l.as_str() == **name))
        .map(|(index, _)| index as u8)
        .collect()
}

/// The pad's rectangle, rotated with its footprint.
///
/// Only quarter turns swap width and height; other angles keep the
/// axis-aligned bounds, matching the rasterizer's approximation.
pub fn pad_rect(pad: &Pad, footprint_rot: f64) -> Rect {
    let swapped = ((footprint_rot.rem_euclid(360.0) / 90.0).round() as i64) % 2 != 0;
    let (w, h) = if swapped {
        (pad.size.1, pad.size.0)
    } else {
        (pad.size.0, pad.size.1)
    };
    Rect {
        x: pad.pos.0 - w / 2.0,
        y: pad.pos.1 - h / 2.0,
        w,
        h,
    }
}

/// Incremental mode only touches nets that have no copper at all yet.
fn already_connected(board: &Board, net_id: i32) -> bool {
    board.segments.iter().any(|s| s.net_id == net_id)
        || board.vias.iter().any(|v| v.net_id == net_id)
}

/// Prim's algorithm over Manhattan distance, which is what a ratsnest MST wants.
fn mst_edges(points: &[(f64, f64)], _grid: &Grid) -> Vec<((f64, f64), (f64, f64))> {
    if points.len() < 2 {
        return Vec::new();
    }
    let mut in_tree = vec![false; points.len()];
    in_tree[0] = true;
    let mut edges = Vec::new();
    for _ in 1..points.len() {
        let mut best: Option<(usize, usize, f64)> = None;
        for i in 0..points.len() {
            if !in_tree[i] {
                continue;
            }
            for j in 0..points.len() {
                if in_tree[j] {
                    continue;
                }
                let d = (points[i].0 - points[j].0).abs() + (points[i].1 - points[j].1).abs();
                if best.map_or(true, |(_, _, bd)| d < bd) {
                    best = Some((i, j, d));
                }
            }
        }
        if let Some((i, j, _)) = best {
            in_tree[j] = true;
            edges.push((points[i], points[j]));
        }
    }
    edges
}

/// One routed connection, as grid cells with a layer index.
#[derive(Debug, Clone)]
pub struct Path {
    pub points: Vec<(i32, i32, u8)>,
}

/// The outcome of one A* call, including what it learned while failing.
struct Search {
    path: Option<Path>,
    expanded: usize,
    closest_h: f64,
    closest_cell: (i32, i32),
    /// Farthest expanded cell from the start, in millimetres.
    reach_mm: f64,
    hit_cap: bool,
}

/// Radius of the pocket a pad's own clearance keeps free around it.
fn pad_escape_radius(board: &Board, at: (f64, f64), net_id: i32, fine: &HashSet<i32>) -> f64 {
    board
        .footprints
        .iter()
        .flat_map(|fp| fp.pads.iter())
        .filter(|p| (p.pos.0 - at.0).abs() < 1e-6 && (p.pos.1 - at.1).abs() < 1e-6)
        .map(|p| p.size.0.max(p.size.1) / 2.0 + pad_keepout(net_id, p.net_id, p.drilled, fine))
        .fold(0.0, f64::max)
}

/// Classify an exhausted search without consulting the straight-line probe.
///
/// A start that never leaves its own pad pocket is blocked; a search that gets
/// within a goal pad's pocket but not to the pad is blocked at the goal.
fn classify_failure(
    search: &Search,
    start_radius: f64,
    goal_radius: f64,
    slack: f64,
) -> FailureKind {
    if search.hit_cap {
        FailureKind::SearchCap
    } else if search.expanded <= 1 || search.reach_mm <= start_radius + slack {
        FailureKind::StartBlocked
    } else if search.closest_h * GRID_MM <= goal_radius + slack {
        FailureKind::GoalBlocked
    } else {
        FailureKind::Exhausted
    }
}

struct Grid {
    origin: (f64, f64),
    w: i32,
    h: i32,
}

impl Grid {
    fn new(outline: Rect) -> Result<Self> {
        // Inset the routable area so copper never runs along the board edge.
        let inset_origin = (
            outline.x + EDGE_CLEARANCE_MM,
            outline.y + EDGE_CLEARANCE_MM,
        );
        let usable_w = outline.w - 2.0 * EDGE_CLEARANCE_MM;
        let usable_h = outline.h - 2.0 * EDGE_CLEARANCE_MM;
        if usable_w <= 0.0 || usable_h <= 0.0 {
            return Err(Error::msg("board is too small to route with edge clearance"));
        }
        let w = (usable_w / GRID_MM).ceil() as i32;
        let h = (usable_h / GRID_MM).ceil() as i32;
        if w <= 0 || h <= 0 {
            return Err(Error::msg("board outline is too small to route"));
        }
        let cells = (w as usize) * (h as usize);
        if cells > MAX_CELLS {
            return Err(Error::msg(format!(
                "board is too large to route at {GRID_MM}mm pitch ({cells} cells); \
                 split the board or raise the pitch"
            )));
        }
        Ok(Grid {
            origin: inset_origin,
            w,
            h,
        })
    }

    fn to_cell(&self, (x, y): (f64, f64)) -> (i32, i32) {
        (
            ((x - self.origin.0) / GRID_MM).round() as i32,
            ((y - self.origin.1) / GRID_MM).round() as i32,
        )
    }

    fn to_mm(&self, (x, y): (i32, i32)) -> (f64, f64) {
        (self.origin.0 + x as f64 * GRID_MM, self.origin.1 + y as f64 * GRID_MM)
    }

    /// Cells whose grid point lies inside a polygon (even-odd rule).
    fn polygon_cells(&self, points: &[(f64, f64)]) -> Vec<(i32, i32)> {
        if points.len() < 3 {
            return Vec::new();
        }
        let pts: Vec<(f64, f64)> = points
            .iter()
            .map(|(x, y)| {
                (
                    (x - self.origin.0) / GRID_MM,
                    (y - self.origin.1) / GRID_MM,
                )
            })
            .collect();
        let min_y = pts
            .iter()
            .map(|p| p.1)
            .fold(f64::INFINITY, f64::min)
            .floor() as i32;
        let max_y = pts
            .iter()
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max)
            .ceil() as i32;
        let mut cells = Vec::new();
        for y in min_y..=max_y {
            let scan = y as f64;
            let mut xs = Vec::new();
            for i in 0..pts.len() {
                let (x1, y1) = pts[i];
                let (x2, y2) = pts[(i + 1) % pts.len()];
                if (y1 <= scan) != (y2 <= scan) {
                    let t = (scan - y1) / (y2 - y1);
                    xs.push(x1 + t * (x2 - x1));
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
            for pair in xs.chunks(2) {
                if pair.len() < 2 {
                    break;
                }
                let start = pair[0].ceil() as i32;
                let end = pair[1].floor() as i32;
                for x in start..=end {
                    if self.inside((x, y)) {
                        cells.push((x, y));
                    }
                }
            }
        }
        cells
    }

    fn paint_polygon(
        &self,
        blocked: &mut HashSet<(i32, i32, u8)>,
        points: &[(f64, f64)],
        layer: u8,
    ) {
        for (x, y) in self.polygon_cells(points) {
            blocked.insert((x, y, layer));
        }
    }

    fn inside(&self, (x, y): (i32, i32)) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h
    }

    fn clamp_cell(&self, (x, y): (i32, i32)) -> (i32, i32) {
        (x.clamp(0, self.w - 1), y.clamp(0, self.h - 1))
    }

    fn paint_rect(
        &self,
        blocked: &mut HashSet<(i32, i32, u8)>,
        rect: Rect,
        layers: &[u8],
        inflate: f64,
    ) {
        let x0 = rect.x - inflate;
        let y0 = rect.y - inflate;
        let x1 = rect.x + rect.w + inflate;
        let y1 = rect.y + rect.h + inflate;
        let (cx0, cy0) = self.to_cell((x0, y0));
        let (cx1, cy1) = self.to_cell((x1, y1));
        // Block cells strictly inside the keep-out. A cell centre exactly on
        // the boundary sits at exactly the required clearance, which is legal —
        // and at fine pitch (0.4 mm QFN) it is the only lane out of a pad.
        const EPS: f64 = 1e-6;
        for y in cy0..=cy1 {
            for x in cx0..=cx1 {
                let (mx, my) = self.to_mm((x, y));
                if mx > x0 + EPS
                    && mx < x1 - EPS
                    && my > y0 + EPS
                    && my < y1 - EPS
                {
                    for layer in layers {
                        blocked.insert((x, y, *layer));
                    }
                }
            }
        }
    }

    /// Layer-agnostic pad keep-out, used for via-placement legality.
    fn paint_rect_cells(
        &self,
        blocked: &mut HashSet<(i32, i32)>,
        rect: Rect,
        inflate: f64,
    ) {
        let (cx0, cy0) = self.to_cell((rect.x - inflate, rect.y - inflate));
        let (cx1, cy1) = self.to_cell((rect.x + rect.w + inflate, rect.y + rect.h + inflate));
        for y in cy0..=cy1 {
            for x in cx0..=cx1 {
                blocked.insert((x, y));
            }
        }
    }

    /// Layer-agnostic track keep-out, used for via-placement legality.
    fn paint_segment_cells(
        &self,
        blocked: &mut HashSet<(i32, i32)>,
        start: (f64, f64),
        end: (f64, f64),
        inflate: f64,
    ) {
        self.for_each_segment_cell(start, end, inflate, |x, y| {
            blocked.insert((x, y));
        });
    }

    fn paint_segment(
        &self,
        blocked: &mut HashSet<(i32, i32, u8)>,
        start: (f64, f64),
        end: (f64, f64),
        layer: u8,
        inflate: f64,
    ) {
        self.for_each_segment_cell(start, end, inflate, |x, y| {
            blocked.insert((x, y, layer));
        });
    }

    fn index(&self, x: i32, y: i32, layer: u8) -> usize {
        ((y as usize * self.w as usize) + x as usize) * 4 + layer as usize
    }

    /// Cells used by copper added in this call, for the retry penalty.
    fn usage(&self, board: &Board, from_seg: usize, from_via: usize, layers: &[&str]) -> Vec<f32> {
        let mut usage = vec![0.0f32; self.w as usize * self.h as usize * 4];
        for seg in &board.segments[from_seg..] {
            let layer = layers.iter().position(|l| *l == seg.layer).unwrap_or(0) as u8;
            self.for_each_segment_cell(seg.start, seg.end, (TRACK_MM + CLEARANCE_MM) / 2.0, |x, y| {
                if self.inside((x, y)) {
                    usage[self.index(x, y, layer)] = 1.0;
                }
            });
        }
        for via in &board.vias[from_via..] {
            let (x, y) = self.to_cell(via.at);
            if self.inside((x, y)) {
                for layer in 0..layers.len() as u8 {
                    usage[self.index(x, y, layer)] = 1.0;
                }
            }
        }
        usage
    }

    /// Rip copper added in this call near `centre`, keeping `keep_net` intact.
    fn rip_near(
        &self,
        board: &mut Board,
        from_seg: usize,
        from_via: usize,
        centre: (f64, f64),
        radius: f64,
        keep_net: i32,
    ) -> Vec<i32> {
        let mut distance: HashMap<i32, f64> = HashMap::new();
        for seg in &board.segments[from_seg..] {
            if seg.net_id == keep_net {
                continue;
            }
            let d = point_segment_distance(centre, seg.start, seg.end);
            distance
                .entry(seg.net_id)
                .and_modify(|best| *best = best.min(d))
                .or_insert(d);
        }
        for via in &board.vias[from_via..] {
            if via.net_id == keep_net {
                continue;
            }
            let d = ((via.at.0 - centre.0).powi(2) + (via.at.1 - centre.1).powi(2)).sqrt();
            distance
                .entry(via.net_id)
                .and_modify(|best| *best = best.min(d))
                .or_insert(d);
        }
        let mut ranked: Vec<(f64, i32)> = distance.into_iter().map(|(net, d)| (d, net)).collect();
        ranked.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal).then(a.1.cmp(&b.1)));
        let mut nets: HashSet<i32> = ranked
            .iter()
            .filter(|(d, _)| *d <= radius)
            .take(MAX_RIP_NETS)
            .map(|(_, net)| *net)
            .collect();
        if nets.is_empty() {
            nets = ranked.iter().take(MAX_RIP_NETS).map(|(_, net)| *net).collect();
        }
        let mut ripped: Vec<i32> = nets.iter().copied().collect();
        ripped.sort_unstable();
        if ripped.is_empty() {
            return ripped;
        }
        let tail: Vec<Segment> = board.segments.drain(from_seg..).filter(|s| !nets.contains(&s.net_id)).collect();
        board.segments.extend(tail);
        let tail: Vec<Via> = board.vias.drain(from_via..).filter(|v| !nets.contains(&v.net_id)).collect();
        board.vias.extend(tail);
        ripped
    }

    fn paint_point(&self, blocked: &mut HashSet<(i32, i32, u8)>, cell: (i32, i32, u8)) {
        blocked.insert(cell);
    }

    fn for_each_segment_cell(
        &self,
        start: (f64, f64),
        end: (f64, f64),
        inflate: f64,
        mut f: impl FnMut(i32, i32),
    ) {
        let (x0, y0) = self.to_cell(start);
        let (x1, y1) = self.to_cell(end);
        let radius = (inflate / GRID_MM).ceil() as i32;
        // Block cells whose centre is strictly inside the inflated centreline.
        // A centre exactly `inflate` away is at exactly the required clearance,
        // which must stay legal: parallel escape lanes from 0.4 mm-pitch pads
        // sit exactly at that distance.
        const EPS: f64 = 1e-6;
        let min_x = x0.min(x1) - radius;
        let max_x = x0.max(x1) + radius;
        let min_y = y0.min(y1) - radius;
        let max_y = y0.max(y1) + radius;
        for y in min_y..=max_y {
            for x in min_x..=max_x {
                if !self.inside((x, y)) {
                    continue;
                }
                if point_segment_distance(self.to_mm((x, y)), start, end) < inflate - EPS {
                    f(x, y);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn astar(
        &self,
        start: (f64, f64),
        goal: (f64, f64),
        blocked: &HashSet<(i32, i32, u8)>,
        via_blocked: &HashSet<(i32, i32)>,
        layers: &[&str],
        start_layer: u8,
        heat: Option<&[f32]>,
        alpha: f64,
        search_cap: usize,
        penalty: Option<&[f32]>,
        congestion_weight: f64,
    ) -> Result<Search> {
        // Pads can sit inside the edge-clearance inset that trims the routing
        // grid. Clamp them to the nearest routable cell and bridge the gap with
        // a short stub when committing the path, rather than refusing the net.
        let start_cell = self.clamp_cell(self.to_cell(start));
        let goal_cell = self.clamp_cell(self.to_cell(goal));

        type Key = GridKey;

        #[derive(PartialEq)]
        struct Entry {
            f: f64,
            key: Key,
        }
        impl Eq for Entry {}
        impl Ord for Entry {
            fn cmp(&self, other: &Self) -> Ordering {
                other.f.partial_cmp(&self.f).unwrap_or(Ordering::Equal)
            }
        }
        impl PartialOrd for Entry {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        let mut open: BinaryHeap<Entry> = BinaryHeap::new();
        let mut g: HashMap<Key, f64> = HashMap::new();
        let mut came: HashMap<Key, Key> = HashMap::new();
        let mut expanded = 0usize;
        let mut closest_h = f64::INFINITY;
        let mut closest_cell = start_cell;
        let mut reach_mm = 0.0f64;
        let start_key: Key = (start_cell.0, start_cell.1, start_layer.min(layers.len() as u8 - 1), 8);
        g.insert(start_key, 0.0);
        open.push(Entry {
            f: self.heuristic(start_cell, goal_cell),
            key: start_key,
        });

        let dirs: [(i32, i32); 8] = [
            (1, 0),
            (1, 1),
            (0, 1),
            (-1, 1),
            (-1, 0),
            (-1, -1),
            (0, -1),
            (1, -1),
        ];

        while let Some(Entry { key, .. }) = open.pop() {
            let current_g = match g.get(&key) {
                Some(v) => *v,
                None => continue,
            };
            expanded += 1;
            if expanded > search_cap {
                return Ok(Search {
                    path: None,
                    expanded,
                    closest_h,
                    closest_cell,
                    reach_mm,
                    hit_cap: true,
                });
            }
            let h = self.heuristic((key.0, key.1), goal_cell);
            if h < closest_h {
                closest_h = h;
                closest_cell = (key.0, key.1);
            }
            let dx = (key.0 - start_cell.0) as f64;
            let dy = (key.1 - start_cell.1) as f64;
            reach_mm = reach_mm.max((dx * dx + dy * dy).sqrt() * GRID_MM);
            if (key.0, key.1) == goal_cell {
                let mut path = vec![key];
                let mut cursor = key;
                while let Some(prev) = came.get(&cursor).copied() {
                    path.push(prev);
                    cursor = prev;
                    if cursor == start_key {
                        break;
                    }
                }
                path.reverse();
                return Ok(Search {
                    path: Some(Path {
                        points: path.into_iter().map(|(x, y, l, _)| (x, y, l)).collect(),
                    }),
                    expanded,
                    closest_h: 0.0,
                    closest_cell: goal_cell,
                    reach_mm,
                    hit_cap: false,
                });
            }

            // Same cell, different layer: a via. Only where a via fits.
            if layers.len() > 1
                && !blocked.contains(&(key.0, key.1, key.2))
                && !via_blocked.contains(&(key.0, key.1))
            {
                for layer in 0..layers.len() as u8 {
                    if layer == key.2 || blocked.contains(&(key.0, key.1, layer)) {
                        continue;
                    }
                    let next: Key = (key.0, key.1, layer, 8);
                    let cost = current_g + VIA_COST;
                    if g.get(&next).map_or(true, |v| cost < *v) {
                        g.insert(next, cost);
                        came.insert(next, key);
                        open.push(Entry {
                            f: cost + self.heuristic((next.0, next.1), goal_cell),
                            key: next,
                        });
                    }
                }
            }

            for (dir_index, (dx, dy)) in dirs.iter().enumerate() {
                let nx = key.0 + dx;
                let ny = key.1 + dy;
                if !self.inside((nx, ny)) {
                    continue;
                }
                if blocked.contains(&(nx, ny, key.2)) {
                    continue;
                }
                let mut step_cost = if *dx != 0 && *dy != 0 {
                    std::f64::consts::SQRT_2
                } else {
                    1.0
                };
                if key.3 != 8 && key.3 != dir_index as u8 {
                    step_cost += BEND_COST;
                }
                if let Some(heat) = heat {
                    let (px, py) = self.heat_pixel((nx, ny));
                    step_cost += alpha * heat[py * crate::raster::GRID_SIZE + px] as f64;
                }
                if let Some(penalty) = penalty {
                    step_cost += congestion_weight * penalty[self.index(nx, ny, key.2)] as f64;
                }
                let next: Key = (nx, ny, key.2, dir_index as u8);
                let cost = current_g + step_cost;
                if g.get(&next).map_or(true, |v| cost < *v) {
                    g.insert(next, cost);
                    came.insert(next, key);
                    open.push(Entry {
                        f: cost + self.heuristic((nx, ny), goal_cell),
                        key: next,
                    });
                }
            }
        }

        Ok(Search {
            path: None,
            expanded,
            closest_h,
            closest_cell,
            reach_mm,
            hit_cap: false,
        })
    }

    /// Map a router cell onto the rasterizer's 256x256 heatmap.
    fn heat_pixel(&self, cell: (i32, i32)) -> (usize, usize) {
        let g = crate::raster::GRID_SIZE as f64 - 1.0;
        let px = (cell.0 as f64 / self.w as f64 * g).clamp(0.0, g) as usize;
        let py = (cell.1 as f64 / self.h as f64 * g).clamp(0.0, g) as usize;
        (px, py)
    }

    fn heuristic(&self, from: (i32, i32), to: (i32, i32)) -> f64 {
        let dx = (from.0 - to.0).abs() as f64;
        let dy = (from.1 - to.1).abs() as f64;
        // Octile distance: admissible for 8-connected movement.
        (dx.max(dy)) + (2.0f64.sqrt() - 1.0) * dx.min(dy)
    }

    fn closest_reach(
        &self,
        start: (f64, f64),
        goal: (f64, f64),
        blocked: &HashSet<(i32, i32, u8)>,
        _layers: &[&str],
    ) -> (f64, f64) {
        // Walk straight from the start toward the goal until we hit an obstacle:
        // that cell is where the router got stuck.
        let a = self.to_cell(start);
        let b = self.to_cell(goal);
        let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
        let mut last = a;
        for step in 1..=steps {
            let t = step as f64 / steps as f64;
            let x = a.0 + ((b.0 - a.0) as f64 * t).round() as i32;
            let y = a.1 + ((b.1 - a.1) as f64 * t).round() as i32;
            let blocked_here = (0..4u8).all(|l| blocked.contains(&(x, y, l)));
            if blocked_here {
                return self.to_mm(last);
            }
            last = (x, y);
        }
        self.to_mm(last)
    }
}

/// Turn a grid path into octilinear copper: straight runs become segments,
/// layer changes become vias.
pub fn path_to_copper(
    path: &Path,
    net_id: i32,
    layers: &[&str],
    origin: (f64, f64),
    width: f64,
) -> (Vec<Segment>, Vec<Via>, f64) {
    let mut segments = Vec::new();
    let mut vias = Vec::new();
    let mut length = 0.0;

    if path.points.is_empty() {
        return (segments, vias, length);
    }

    let mm = |p: (i32, i32, u8), origin: (f64, f64)| {
        (
            origin.0 + p.0 as f64 * GRID_MM,
            origin.1 + p.1 as f64 * GRID_MM,
        )
    };
    let mut run_start = path.points[0];
    let mut last = path.points[0];
    let mut last_dir: Option<(i32, i32)> = None;

    let flush = |from: (i32, i32, u8),
                     to: (i32, i32, u8),
                     segments: &mut Vec<Segment>,
                     length: &mut f64| {
        if from.0 == to.0 && from.1 == to.1 {
            return;
        }
        let a = mm(from, origin);
        let b = mm(to, origin);
        segments.push(Segment {
            start: a,
            end: b,
            width,
            layer: layers[from.2 as usize].to_string(),
            net_id,
        });
        *length += ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    };

    for point in path.points.iter().skip(1) {
        if point.2 != last.2 {
            flush(run_start, last, &mut segments, &mut length);
            vias.push(Via {
                at: mm(last, origin),
                size: VIA_MM,
                drill: VIA_DRILL_MM,
                net_id,
            });
            run_start = *point;
            last = *point;
            last_dir = None;
            continue;
        }
        let dir = (point.0 - last.0, point.1 - last.1);
        if let Some(prev) = last_dir {
            if prev != dir {
                flush(run_start, last, &mut segments, &mut length);
                run_start = last;
            }
        }
        last_dir = Some(dir);
        last = *point;
    }
    flush(run_start, last, &mut segments, &mut length);

    (segments, vias, length)
}

#[cfg(test)]
mod tests {
    use super::{
        clearance_between, endpoint_via_fits, endpoint_via_site, pad_keepout, track_keepout,
        track_width, via_pad_keepout, Grid, CLEARANCE_MM, FINE_CLEARANCE_MM, FINE_TRACK_MM,
        HOLE_CLEARANCE_MM, TRACK_MM, VIA_MM,
    };
    use std::collections::HashSet;

    #[test]
    fn clearance_inflation_is_per_obstacle_type() {
        let fine = HashSet::new();
        // Two 0.2 mm tracks need 0.4 mm centre-to-centre for 0.2 mm edge
        // clearance; a track needs only 0.3 mm from a pad's copper edge.
        assert!((track_keepout(2, 2, TRACK_MM, &fine) - 0.4).abs() < 1e-9);
        assert!(
            (pad_keepout(2, 2, false, &fine) - 0.3).abs() < 1e-9,
            "pad inflation {}",
            pad_keepout(2, 2, false, &fine)
        );
    }

    #[test]
    fn drill_only_pads_keep_kicads_hole_clearance() {
        // `ferrite new` emits switch and connector holes as pads with no net.
        // KiCad checks copper against those with the board's *hole* clearance
        // (0.25 mm), which is larger than the trace clearance the router uses,
        // so the keepout has to take the larger of the two. The macropad's K4
        // net came out 0.235 mm from a switch hole and failed DRC.
        let fine = HashSet::new();
        assert!(
            pad_keepout(2, 0, true, &fine) >= HOLE_CLEARANCE_MM + track_width(2, &fine) / 2.0,
            "netted pad keepout {} is under the hole clearance",
            pad_keepout(2, 0, true, &fine)
        );
        assert!(
            via_pad_keepout(2, 0, true, &fine) >= HOLE_CLEARANCE_MM + VIA_MM / 2.0,
            "via keepout {} is under the hole clearance",
            via_pad_keepout(2, 0, true, &fine)
        );
        // Fine nets neck down for trace clearance, never below the hole rule.
        let mut f = HashSet::new();
        f.insert(1);
        assert!(
            pad_keepout(1, 0, true, &f) >= HOLE_CLEARANCE_MM + FINE_TRACK_MM / 2.0,
            "fine net keepout {} is under the hole clearance",
            pad_keepout(1, 0, true, &f)
        );
        // A copper pad with no net (an unused connector pin) has no hole, so it
        // keeps ordinary trace clearance: inflating it would choke the USB-C
        // pad row and cost routability on board 12.
        assert!(
            (pad_keepout(2, 0, false, &fine) - (CLEARANCE_MM + track_width(2, &fine) / 2.0 + 0.02)).abs() < 1e-9,
            "unused copper pad keepout {}",
            pad_keepout(2, 0, false, &fine)
        );
    }

    #[test]
    fn fine_nets_get_neckdown_rules() {
        let mut fine = HashSet::new();
        fine.insert(1);
        assert_eq!(track_width(1, &fine), FINE_TRACK_MM);
        assert_eq!(clearance_between(1, 1, &fine), FINE_CLEARANCE_MM);
        // A Fine net still keeps 0.2 mm from a Default net.
        assert_eq!(clearance_between(1, 2, &fine), CLEARANCE_MM);
        assert_eq!(track_width(2, &fine), TRACK_MM);
    }

    #[test]
    fn rip_near_removes_only_nearby_added_copper() {
        use crate::pcb::model::{Board, Rect, Segment};
        let mut board = Board {
            outline: Some(Rect { x: 0.0, y: 0.0, w: 20.0, h: 20.0 }),
            ..Board::default()
        };
        board.segments.extend([
            Segment { start: (5.0, 10.0), end: (7.0, 10.0), width: 0.2, layer: "F.Cu".into(), net_id: 1 },
            Segment { start: (6.0, 9.0), end: (6.0, 11.0), width: 0.2, layer: "F.Cu".into(), net_id: 2 },
            Segment { start: (15.0, 10.0), end: (17.0, 10.0), width: 0.2, layer: "F.Cu".into(), net_id: 3 },
        ]);
        let grid = Grid::new(board.outline.unwrap()).unwrap();
        let ripped = grid.rip_near(&mut board, 0, 0, (6.0, 10.0), 1.5, 1);
        assert_eq!(ripped, vec![2]);
        assert_eq!(board.segments.len(), 2);
        assert!(board.segments.iter().any(|s| s.net_id == 1));
        assert!(board.segments.iter().any(|s| s.net_id == 3));
    }

    #[test]
    fn endpoint_via_site_steps_off_a_blocked_cell() {
        use crate::pcb::model::{Board, Footprint, Net, Pad, Rect};
        let mut board = Board {
            layers: 2,
            outline: Some(Rect { x: 0.0, y: 0.0, w: 20.0, h: 20.0 }),
            nets: vec![
                Net { id: 0, name: String::new() },
                Net { id: 1, name: "SIG".into() },
                Net { id: 2, name: "OTHER".into() },
            ],
            ..Board::default()
        };
        // A foreign pad sits just far enough from the arrival cell to keep a
        // 0.5 mm via out, while leaving a legal neighbouring cell behind it.
        board.footprints.push(Footprint {
            reference: "R1".into(),
            at: (10.4, 10.0),
            rot: 0.0,
            pads: vec![Pad {
                number: "1".into(),
                net_id: 2,
                pos: (10.4, 10.0),
                offset: (0.0, 0.0),
                size: (0.2, 0.2),
                layers: vec!["F.Cu".into()],
                drilled: false,
            }],
            courtyard: None,
            dnp: false,
            locked: false,
        });
        let grid = Grid::new(board.outline.unwrap()).unwrap();
        let layers = ["F.Cu", "B.Cu"];
        let fine = HashSet::new();
        let at = (10.0, 10.0);
        assert!(!endpoint_via_fits(&board, 1, at, &fine));
        let site = endpoint_via_site(&board, &grid, &layers, 1, at, 1, 0, &fine)
            .expect("a neighbouring cell must host the via");
        assert_ne!(site, at);
        assert!(endpoint_via_fits(&board, 1, site, &fine));
    }

}



