//! Simulated-annealing placement.
//!
//! Locked anchors (edge connectors, mounting holes, `--lock-existing` parts) are
//! immutable, but still count toward HPWL, overlap, and congestion.

use std::collections::BTreeSet;

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use crate::error::{Error, Result};
use crate::ml::DensityModel;
use crate::pcb::model::{Board, Footprint, Rect};
use crate::raster::board_to_input;

/// Minimum gap kept between courtyards, in millimetres.
pub const MIN_GAP: f64 = 0.2;
/// Placement grid, in millimetres.
pub const SNAP_MM: f64 = 0.1;

#[derive(Debug, Clone)]
pub struct PlaceOptions {
    pub lock: Vec<String>,
    /// Keep every footprint that already has a position.
    pub lock_existing: bool,
    /// Low temperature, small radius: nudge rather than rearrange.
    pub warm_start: bool,
    pub seed: u64,
    pub no_ml: bool,
    /// SA budget; the default is a few seconds on a small board.
    pub steps: usize,
    /// How often the density heatmap is recomputed, in SA steps.
    pub heat_period: usize,
}

impl Default for PlaceOptions {
    fn default() -> Self {
        Self {
            lock: Vec::new(),
            lock_existing: false,
            warm_start: false,
            seed: 42,
            no_ml: false,
            steps: 20_000,
            heat_period: 500,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PlaceReport {
    pub overlaps: usize,
    pub edge_overflows: usize,
    pub hpwl_mm: f64,
    pub hotspot: f32,
    pub max_displacement_mm: f64,
}

/// Measure a placement without changing it.
pub fn evaluate(board: &Board) -> PlaceReport {
    let outline = board.outline;
    let boxes: Vec<Rect> = board.footprints.iter().map(Footprint::bounds).collect();
    PlaceReport {
        overlaps: count_overlaps(&boxes),
        edge_overflows: outline.map_or(0, |o| count_edge_overflow(&boxes, &o)),
        hpwl_mm: hpwl(board),
        hotspot: 0.0,
        max_displacement_mm: 0.0,
    }
}

pub fn anneal(
    board: &mut Board,
    opts: &PlaceOptions,
    model: Option<&dyn DensityModel>,
) -> Result<PlaceReport> {
    let outline = board
        .outline
        .ok_or_else(|| Error::msg("cannot place a board with no Edge.Cuts outline"))?;
    if board.footprints.is_empty() {
        return Ok(PlaceReport::default());
    }

    let locked: BTreeSet<&str> = opts.lock.iter().map(String::as_str).collect();
    let is_locked = |fp: &Footprint, _index: usize| -> bool {
        if locked.contains(fp.reference.as_str()) {
            return true;
        }
        if fp.reference.starts_with("H") && fp.pads.iter().all(|p| p.net_id == 0) {
            // Mounting holes carry no nets and should not wander.
            return true;
        }
        opts.lock_existing && fp.at != (0.0, 0.0)
    };
    let movable: Vec<usize> = board
        .footprints
        .iter()
        .enumerate()
        .filter(|(i, fp)| !is_locked(fp, *i))
        .map(|(i, _)| i)
        .collect();

    let start: Vec<(f64, f64, f64)> = board
        .footprints
        .iter()
        .map(|fp| (fp.at.0, fp.at.1, fp.rot))
        .collect();

    if movable.is_empty() {
        let mut report = evaluate(board);
        report.max_displacement_mm = 0.0;
        return Ok(report);
    }

    let mut rng = ChaCha8Rng::seed_from_u64(opts.seed);
    let (t_init, radius) = if opts.warm_start {
        (5.0, outline.w.min(outline.h) * 0.05)
    } else {
        (100.0, outline.w.max(outline.h) * 0.5)
    };
    let steps = opts.steps.max(1);
    let mut temperature = t_init;
    let cooling = (0.01f64 / t_init).powf(1.0 / steps as f64);

    let w_ov = 40.0;
    let w_ml = 0.02;
    // Warm starts stay local: displacement from the starting placement costs.
    let w_anchor = if opts.warm_start { 0.5 } else { 0.0 };

    let mut boxes: Vec<Rect> = board.footprints.iter().map(Footprint::bounds).collect();
    let mut current_hpwl = hpwl(board);
    let mut current_penalty = penalty(&boxes, &outline);
    let mut best = start.clone();
    let mut current_anchor = anchor_penalty(board, &start);
    let mut best_score = current_hpwl + w_ov * current_penalty + w_anchor * current_anchor;

    // The density prior is expensive (~170 ms per 256x256 inference), so it is
    // evaluated on a cadence and held as a stale-but-directional heatmap while
    // the annealer explores. Per-move scoring is then a cheap table lookup at
    // each pad, which is what makes the term affect individual candidate moves.
    let use_prior = model.is_some() && !opts.no_ml;
    let heat_period = opts.heat_period.max(1);
    let mut heat: Option<Vec<f32>> = None;
    let mut current_hotspot = 0.0f32;

    for step in 0..steps {
        let index = movable[rng.gen_range(0..movable.len())];
        let (old_x, old_y, old_rot) = {
            let fp = &board.footprints[index];
            (fp.at.0, fp.at.1, fp.rot)
        };
        let mut new_x = old_x;
        let mut new_y = old_y;
        let mut new_rot = old_rot;

        let roll: f64 = rng.gen();
        if roll < 0.70 {
            let delta = radius * (temperature / t_init).max(0.02);
            new_x += rng.gen_range(-delta..=delta);
            new_y += rng.gen_range(-delta..=delta);
        } else if roll < 0.90 {
            let quarter: i64 = rng.gen_range(0..4);
            let steps = (old_rot / 90.0).round() as i64 + quarter + 1;
            new_rot = (steps.rem_euclid(4) * 90) as f64;
        } else {
            let other_index = movable[rng.gen_range(0..movable.len())];
            if other_index != index {
                let other = &board.footprints[other_index];
                new_x = other.at.0;
                new_y = other.at.1;
            }
        }

        new_x = snap(new_x);
        new_y = snap(new_y);

        let old_hotspot = match (&heat, outline) {
            (Some(heat), outline) => pad_heat_score(board, heat, &outline),
            _ => 0.0,
        };
        let previous = (board.footprints[index].at, board.footprints[index].rot);
        board.footprints[index].reposition((new_x, new_y), new_rot);
        let new_box = board.footprints[index].bounds();
        let old_box = boxes[index];

        boxes[index] = new_box;
        let new_penalty = penalty(&boxes, &outline);
        let new_hpwl = hpwl(board);

        // Cheap per-candidate scores: a table lookup at each pad, on both the
        // pre-move and post-move placement. Without both, the term cancels.
        let new_hotspot = match (&heat, outline) {
            (Some(heat), outline) => pad_heat_score(board, heat, &outline),
            _ => 0.0,
        };

        // Refresh the heatmap from the current placement, on a cadence.
        if use_prior && step % heat_period == 0 {
            if let Some(m) = model {
                let grid = board_to_input(board)?;
                let flat: Vec<f32> = grid.as_standard_layout().iter().copied().collect();
                heat = Some(m.predict(&flat)?);
            }
        }
        let new_anchor = anchor_penalty(board, &start);
        let new_score =
            new_hpwl + w_ov * new_penalty + w_ml * new_hotspot as f64 + w_anchor * new_anchor;
        let old_score = current_hpwl
            + w_ov * current_penalty
            + w_ml * old_hotspot as f64
            + w_anchor * current_anchor;

        let delta = new_score - old_score;
        let accept = delta <= 0.0 || rng.gen::<f64>() < (-delta / temperature.max(1e-9)).exp();

        if accept {
            current_hpwl = new_hpwl;
            current_penalty = new_penalty;
            current_anchor = new_anchor;
            current_hotspot = new_hotspot;
            if new_score < best_score {
                best_score = new_score;
                best = board
                    .footprints
                    .iter()
                    .map(|fp| (fp.at.0, fp.at.1, fp.rot))
                    .collect();
            }
        } else {
            board.footprints[index].reposition(previous.0, previous.1);
            boxes[index] = old_box;
        }

        temperature *= cooling;
    }

    for (index, (x, y, rot)) in best.iter().enumerate() {
        board.footprints[index].reposition((*x, *y), *rot);
    }

    let mut report = evaluate(board);
    report.hotspot = current_hotspot;
    report.max_displacement_mm = start
        .iter()
        .zip(board.footprints.iter())
        .map(|((x, y, _), fp)| ((fp.at.0 - x).powi(2) + (fp.at.1 - y).powi(2)).sqrt())
        .fold(0.0f64, f64::max);
    Ok(report)
}

/// Sum of the prior's density under every pad, normalised by pad count.
///
/// Cheap enough to evaluate per candidate move: one table lookup per pad.
fn pad_heat_score(board: &Board, heat: &[f32], outline: &Rect) -> f32 {
    let Ok((scale, offset)) = crate::raster::mapping(&Board {
        outline: Some(*outline),
        ..Board::default()
    }) else {
        return 0.0;
    };
    let grid = crate::raster::GRID_SIZE;
    let mut total = 0.0f32;
    let mut count = 0usize;
    for fp in &board.footprints {
        for pad in &fp.pads {
            let (px, py) = (offset.0 + scale * pad.pos.0, offset.1 + scale * pad.pos.1);
            // Off-board pads are the worst possible outcome, not a free pass.
            // Skipping them would reward the prior for pushing footprints out.
            if px < 0.0 || py < 0.0 || px >= grid as f64 || py >= grid as f64 {
                total += 1.0;
                count += 1;
                continue;
            }
            total += heat[py as usize * grid + px as usize];
            count += 1;
        }
    }
    if count == 0 {
        0.0
    } else {
        total / count as f32
    }
}

/// Sum of squared displacement from the starting placement, in mm^2.
fn anchor_penalty(board: &Board, start: &[(f64, f64, f64)]) -> f64 {
    board
        .footprints
        .iter()
        .zip(start.iter())
        .map(|(fp, (x, y, _))| (fp.at.0 - x).powi(2) + (fp.at.1 - y).powi(2))
        .sum()
}

fn snap(v: f64) -> f64 {
    (v / SNAP_MM).round() * SNAP_MM
}

fn penalty(boxes: &[Rect], outline: &Rect) -> f64 {
    (count_overlaps(boxes) as f64) * 10.0 + edge_overflow_mm(boxes, outline)
}

/// Total distance every box crosses the outline, in millimetres.
///
/// A count alone is flat: once a footprint is barely outside, moving it a
/// quarter of a metre further costs nothing, which the annealer exploits.
fn edge_overflow_mm(boxes: &[Rect], outline: &Rect) -> f64 {
    boxes
        .iter()
        .map(|b| {
            let left = (outline.x - b.x).max(0.0);
            let top = (outline.y - b.y).max(0.0);
            let right = (b.x + b.w - (outline.x + outline.w)).max(0.0);
            let bottom = (b.y + b.h - (outline.y + outline.h)).max(0.0);
            left + top + right + bottom
        })
        .sum()
}

fn count_overlaps(boxes: &[Rect]) -> usize {
    let mut count = 0;
    for i in 0..boxes.len() {
        for j in (i + 1)..boxes.len() {
            if boxes[i].intersects(&boxes[j]) {
                count += 1;
            }
        }
    }
    count
}

fn count_edge_overflow(boxes: &[Rect], outline: &Rect) -> usize {
    boxes
        .iter()
        .filter(|b| {
            b.x < outline.x
                || b.y < outline.y
                || b.x + b.w > outline.x + outline.w
                || b.y + b.h > outline.y + outline.h
        })
        .count()
}

/// Half-perimeter wirelength over nets with at least two pads.
fn hpwl(board: &Board) -> f64 {
    let mut total = 0.0;
    let mut net_ids: Vec<i32> = board
        .nets
        .iter()
        .filter(|n| n.id != 0 && !n.name.is_empty())
        .map(|n| n.id)
        .collect();
    net_ids.sort_unstable();
    net_ids.dedup();

    for id in net_ids {
        let points: Vec<(f64, f64)> = board
            .footprints
            .iter()
            .flat_map(|fp| fp.pads.iter())
            .filter(|p| p.net_id == id)
            .map(|p| p.pos)
            .collect();
        if points.len() < 2 {
            continue;
        }
        let min_x = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let max_x = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
        let min_y = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        let max_y = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
        total += (max_x - min_x) + (max_y - min_y);
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcb::model::Pad;

    #[test]
    fn pads_outside_the_board_score_as_hot_not_free() {
        // A pad mapped outside the 256x256 grid is off the board. Skipping it
        // makes moving a footprint arbitrarily far outside cheaper than keeping
        // it on-board, which lets the density prior game its own score.
        let board = Board {
            footprints: vec![Footprint {
                reference: "U1".into(),
                at: (1000.0, 1000.0),
                rot: 0.0,
                pads: vec![Pad {
                    number: "1".into(),
                    net_id: 1,
                    pos: (1000.0, 1000.0),
                    offset: (0.0, 0.0),
                    size: (0.5, 0.5),
                    layers: vec!["F.Cu".into()],
                }],
                courtyard: None,
                dnp: false,
                locked: false,
            }],
            ..Board::default()
        };
        let outline = Rect {
            x: 0.0,
            y: 0.0,
            w: 50.0,
            h: 40.0,
        };
        let heat = vec![0.0f32; crate::raster::GRID_SIZE * crate::raster::GRID_SIZE];

        let score = pad_heat_score(&board, &heat, &outline);
        assert_eq!(
            score, 1.0,
            "off-board pads must be maximally hot, not skipped"
        );
    }

    #[test]
    fn edge_penalty_grows_with_distance_outside() {
        // A flat count per footprint makes 250 mm outside cost the same as
        // 1 mm outside, so the annealer can park parts arbitrarily far away.
        let outline = Rect {
            x: 0.0,
            y: 0.0,
            w: 50.0,
            h: 40.0,
        };
        let near = Rect {
            x: -1.0,
            y: 10.0,
            w: 2.0,
            h: 2.0,
        };
        let far = Rect {
            x: -250.0,
            y: 10.0,
            w: 2.0,
            h: 2.0,
        };

        let near_penalty = penalty(&[near], &outline);
        let far_penalty = penalty(&[far], &outline);
        assert!(
            far_penalty > near_penalty + 100.0,
            "far overflow {far_penalty} must cost much more than near overflow {near_penalty}"
        );
    }
}
