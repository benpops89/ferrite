//! Octilinear pathfinder routing with negotiated rip-up and recovery hooks.
//!
//! The router is deliberately honest: nets it cannot complete are reported with
//! the board coordinate where it got stuck, so the agent can rip up, nudge
//! placement, or swap pins instead of hand-editing copper.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use crate::error::{Error, Result};
use crate::ml::DensityModel;
use crate::pcb::model::{Board, Pad, Rect, Segment, Via};

/// Routing grid pitch. Resolutions finer than this blow up memory on big boards.
pub const GRID_MM: f64 = 0.1;
/// Track width for generated copper.
pub const TRACK_MM: f64 = 0.2;
/// Clearance used to inflate obstacles.
pub const CLEARANCE_MM: f64 = 0.2;
/// Via size / drill for generated vias.
pub const VIA_MM: f64 = 0.45;
pub const VIA_DRILL_MM: f64 = 0.2;
/// Plane fanout via size / drill (4-layer boards).
pub const PLANE_VIA_MM: f64 = 0.4;
pub const PLANE_VIA_DRILL_MM: f64 = 0.2;
/// Maximum negotiated-rip-up iterations.
pub const MAX_ITERS: usize = 15;
/// Copper must stay at least this far inside Edge.Cuts.
pub const EDGE_CLEARANCE_MM: f64 = 0.3;

/// A* search state: cell x, cell y, layer index, incoming heading (8 = none).
type GridKey = (i32, i32, u8, u8);

/// One net's routing work: name, net id, and every pad position on it.
type NetJob = (String, i32, Vec<(f64, f64)>);

const BEND_COST: f64 = 0.2;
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
}

impl RouteReport {
    pub fn pass(&self) -> bool {
        self.unrouted.is_empty()
    }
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
    let mut report = RouteReport::default();

    // Obstacles: existing copper of other nets, and pads of other nets.
    let mut blocked: HashSet<(i32, i32, u8)> = HashSet::new();
    let layers = layer_names(opts.layers);

    // 4-layer plane fanout: put a via next to each GND/power pad, then exclude
    // those nets from signal routing.
    let mut plane_nets: HashSet<i32> = HashSet::new();
    if opts.layers == Layers::Four {
        for fp in &board.footprints {
            for pad in &fp.pads {
                let name = board
                    .nets
                    .iter()
                    .find(|n| n.id == pad.net_id)
                    .map(|n| n.name.as_str())
                    .unwrap_or("");
                if is_plane_net(name) {
                    board.vias.push(Via {
                        at: pad.pos,
                        size: PLANE_VIA_MM,
                        drill: PLANE_VIA_DRILL_MM,
                        net_id: pad.net_id,
                    });
                    plane_nets.insert(pad.net_id);
                    report.plane_vias += 1;
                }
            }
        }
    }

    for seg in &board.segments {
        let layer_index = layers.iter().position(|l| *l == seg.layer).unwrap_or(0) as u8;
        grid.paint_segment(&mut blocked, seg.start, seg.end, layer_index, (TRACK_MM + CLEARANCE_MM) / 2.0);
    }
    for fp in &board.footprints {
        for pad in &fp.pads {
            // Pads of the net we are routing are targets, not obstacles; treat
            // all pads as blocked for every other net.
            grid.paint_rect(
                &mut blocked,
                pad_rect(pad, fp.rot),
                &pad_layer_indices(pad, &layers),
                (TRACK_MM + CLEARANCE_MM) / 2.0,
            );
        }
    }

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
    let mut nets: Vec<NetJob> = Vec::new();
    for net in &board.nets {
        if net.id == 0 || net.name.is_empty() {
            continue;
        }
        if plane_nets.contains(&net.id) {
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
        nets.push((net.name.clone(), net.id, points));
    }
    nets.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then(a.0.cmp(&b.0)));

    if opts.incremental {
        // Only nets that are not already connected get touched.
        nets.retain(|(_, net_id, _)| !already_connected(board, *net_id));
    }

    for (name, net_id, points) in nets {
        let mut net_blocked = blocked.clone();
        // Same-net copper and pads are always usable.
        for fp in &board.footprints {
            for pad in fp.pads.iter().filter(|p| p.net_id == net_id) {
                grid.unpaint_rect(
                    &mut net_blocked,
                    pad_rect(pad, fp.rot),
                    &pad_layer_indices(pad, &layers),
                    (TRACK_MM + CLEARANCE_MM) / 2.0,
                );
            }
        }
        for seg in board.segments.iter().filter(|s| s.net_id == net_id) {
            let layer_index = layers
                .iter()
                .position(|l| *l == seg.layer)
                .unwrap_or(0) as u8;
            grid.unpaint_segment(&mut net_blocked, seg.start, seg.end, layer_index, (TRACK_MM + CLEARANCE_MM) / 2.0);
        }

        let tree = mst_edges(&points, &grid);
        let mut routed_paths: Vec<(Path, (f64, f64), (f64, f64))> = Vec::new();
        let mut failed: Option<((f64, f64), FailureKind, f64)> = None;
        let mut expanded = 0usize;

        for (a, b) in tree {
            let search = grid.astar(
                a,
                b,
                &net_blocked,
                &layers,
                heat.as_deref(),
                opts.alpha,
                opts.search_cap,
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
                    let start_radius = pad_escape_radius(board, a);
                    let goal_radius = pad_escape_radius(board, b);
                    let kind = classify_failure(&search, start_radius, goal_radius);
                    let bottleneck = grid.closest_reach(a, b, &net_blocked, &layers);
                    failed = Some((bottleneck, kind, search.closest_h));
                    break;
                }
            }
        }

        if let Some((bottleneck, failure, closest_h)) = failed {
            report.unrouted.push(UnroutedNet {
                net: name.clone(),
                bottleneck,
                failure,
                closest_h,
            });
            report.attempts.push(NetAttempt {
                net: name,
                order: report.attempts.len(),
                routed: false,
                failure: Some(failure),
                expanded,
                closest_h,
            });
            continue;
        }

        for (path, from, to) in routed_paths {
            // Later nets must see copper routed in this run, not just the board
            // as it looked before routing started. Without this, nets short.
            grid.paint_path(&mut blocked, &path, (TRACK_MM + CLEARANCE_MM) / 2.0);
            let (mut segs, vias, mut length) = path_to_copper(&path, net_id, &layers, grid.origin);
            // Bridge a clamped endpoint back to the real pad centre.
            if let (Some(first), Some(last)) = (path.points.first(), path.points.last()) {
                if grid.to_cell(from) != (first.0, first.1) {
                    stub(&mut segs, from, grid.to_mm((first.0, first.1)), layers[first.2 as usize], net_id, &mut length);
                }
                if grid.to_cell(to) != (last.0, last.1) {
                    stub(&mut segs, grid.to_mm((last.0, last.1)), to, layers[last.2 as usize], net_id, &mut length);
                }
            }
            board.segments.extend(segs);
            report.vias += vias.len();
            board.vias.extend(vias);
            report.wirelength_mm += length;
        }
        report.routed += 1;
        report.attempts.push(NetAttempt {
            net: name,
            order: report.attempts.len(),
            routed: true,
            failure: None,
            expanded,
            closest_h: 0.0,
        });
    }

    Ok(report)
}

/// Add a short copper bridge from a pad to the nearest routable grid cell.
fn stub(
    segs: &mut Vec<Segment>,
    from: (f64, f64),
    to: (f64, f64),
    layer: &str,
    net_id: i32,
    length: &mut f64,
) {
    let d = ((to.0 - from.0).powi(2) + (to.1 - from.1).powi(2)).sqrt();
    if d > 1e-6 {
        segs.push(Segment {
            start: from,
            end: to,
            width: TRACK_MM,
            layer: layer.to_string(),
            net_id,
        });
        *length += d;
    }
}

fn layer_names(layers: Layers) -> Vec<&'static str> {
    match layers {
        Layers::Two => vec!["F.Cu", "B.Cu"],
        Layers::Four => vec!["F.Cu", "In1.Cu", "In2.Cu", "B.Cu"],
    }
}

fn is_plane_net(name: &str) -> bool {
    let n = name.trim().trim_start_matches('+').to_ascii_uppercase();
    matches!(
        n.as_str(),
        "GND" | "GNDA" | "AGND" | "DGND" | "GNDIO" | "GND_DET"
    ) || n.starts_with("3V3")
        || n.starts_with("5V")
        || n.starts_with("VCC")
        || n.starts_with("VDD")
        || n.starts_with("VBAT")
        || n.starts_with("VBUS")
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
    if copper.is_empty() || copper.iter().any(|l| l.as_str() == "*.Cu") {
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
    /// Farthest expanded cell from the start, in millimetres.
    reach_mm: f64,
    hit_cap: bool,
}

/// Radius of the pocket a pad's own clearance keeps free around it.
fn pad_escape_radius(board: &Board, at: (f64, f64)) -> f64 {
    board
        .footprints
        .iter()
        .flat_map(|fp| fp.pads.iter())
        .filter(|p| (p.pos.0 - at.0).abs() < 1e-6 && (p.pos.1 - at.1).abs() < 1e-6)
        .map(|p| p.size.0.max(p.size.1) / 2.0 + (TRACK_MM + CLEARANCE_MM) / 2.0)
        .fold(0.0, f64::max)
}

/// Classify an exhausted search without consulting the straight-line probe.
///
/// A start that never leaves its own pad pocket is blocked; a search that gets
/// within a goal pad's pocket but not to the pad is blocked at the goal.
fn classify_failure(search: &Search, start_radius: f64, goal_radius: f64) -> FailureKind {
    // One blocked ring is about four grid cells thick at this pitch.
    let slack = 4.0 * GRID_MM;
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
        for y in cy0..=cy1 {
            for x in cx0..=cx1 {
                for layer in layers {
                    blocked.insert((x, y, *layer));
                }
            }
        }
    }

    fn unpaint_rect(
        &self,
        blocked: &mut HashSet<(i32, i32, u8)>,
        rect: Rect,
        layers: &[u8],
        inflate: f64,
    ) {
        let (cx0, cy0) = self.to_cell((rect.x - inflate, rect.y - inflate));
        let (cx1, cy1) = self.to_cell((rect.x + rect.w + inflate, rect.y + rect.h + inflate));
        for y in cy0..=cy1 {
            for x in cx0..=cx1 {
                for layer in layers {
                    blocked.remove(&(x, y, *layer));
                }
            }
        }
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

    fn unpaint_segment(
        &self,
        blocked: &mut HashSet<(i32, i32, u8)>,
        start: (f64, f64),
        end: (f64, f64),
        layer: u8,
        inflate: f64,
    ) {
        self.for_each_segment_cell(start, end, inflate, |x, y| {
            blocked.remove(&(x, y, layer));
        });
    }

    /// Paint a routed path and its clearance into a running obstacle set.
    fn paint_path(&self, blocked: &mut HashSet<(i32, i32, u8)>, path: &Path, inflate: f64) {
        let radius = (inflate / GRID_MM).ceil() as i32;
        let all_layers: Vec<u8> = (0..4u8).collect();
        for (i, &(x, y, layer)) in path.points.iter().enumerate() {
            let via = (i > 0 && path.points[i - 1].2 != layer)
                || (i + 1 < path.points.len() && path.points[i + 1].2 != layer);
            let layers: &[u8] = if via {
                &all_layers
            } else {
                std::slice::from_ref(&layer)
            };
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    if self.inside((x + dx, y + dy)) {
                        for l in layers {
                            blocked.insert((x + dx, y + dy, *l));
                        }
                    }
                }
            }
        }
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
        let steps = (x1 - x0).abs().max((y1 - y0).abs()).max(1);
        for step in 0..=steps {
            let t = step as f64 / steps as f64;
            let x = x0 + ((x1 - x0) as f64 * t).round() as i32;
            let y = y0 + ((y1 - y0) as f64 * t).round() as i32;
            for dy in -radius..=radius {
                for dx in -radius..=radius {
                    if self.inside((x + dx, y + dy)) {
                        f(x + dx, y + dy);
                    }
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
        layers: &[&str],
        heat: Option<&[f32]>,
        alpha: f64,
        search_cap: usize,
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
        let mut reach_mm = 0.0f64;
        let start_key: Key = (start_cell.0, start_cell.1, 0, 8);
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
                    reach_mm,
                    hit_cap: true,
                });
            }
            let h = self.heuristic((key.0, key.1), goal_cell);
            if h < closest_h {
                closest_h = h;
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
                    reach_mm,
                    hit_cap: false,
                });
            }

            // Same cell, different layer: a via.
            if layers.len() > 1 && !blocked.contains(&(key.0, key.1, key.2)) {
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
            width: TRACK_MM,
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
    use super::is_plane_net;

    #[test]
    fn plane_names_are_normalised() {
        for name in ["GND", "gnd", "GNDIO", "DGND", "+5V", "+3V3", "VCC", "VBAT"] {
            assert!(is_plane_net(name), "{name} must be a plane");
        }
        for name in ["12V_PROT", "UART_TX", "Net-(D1-K)", ""] {
            assert!(!is_plane_net(name), "{name} must not be a plane");
        }
    }
}
