//! Board -> tensor rasterizer shared by training-data export and live inference.
//!
//! One rasterizer means zero train/serve skew: `ferrite export-dataset` and the
//! placer/router see the board exactly the same way.

use ndarray::Array3;

use crate::error::{Error, Result};
use crate::pcb::model::{Board, Rect};

/// Spatial resolution of the density prior.
pub const GRID_SIZE: usize = 256;
/// The longest board edge maps to this many pixels, leaving a border margin.
pub const CONTENT_PX: f64 = 240.0;
/// Names treated as planes/power on 4-layer boards.
const POWER_NET_NAMES: [&str; 6] = ["GND", "GNDA", "AGND", "3V3", "3.3V", "5V"];

/// Uniform millimetre -> pixel transform for a board.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mapping {
    pub scale: f64,
    pub offset: (f64, f64),
}

impl Mapping {
    /// Centre of the pixel containing this board coordinate.
    pub fn to_px(&self, (x, y): (f64, f64)) -> (f64, f64) {
        (
            self.offset.0 + self.scale * x,
            self.offset.1 + self.scale * y,
        )
    }

    pub fn px_index(&self, (x, y): (f64, f64)) -> Option<(usize, usize)> {
        let (px, py) = self.to_px((x, y));
        if px < 0.0 || py < 0.0 {
            return None;
        }
        let (px, py) = (px.floor() as usize, py.floor() as usize);
        if px >= GRID_SIZE || py >= GRID_SIZE {
            return None;
        }
        Some((px, py))
    }
}

fn outline_of(board: &Board) -> Result<Rect> {
    board.outline.ok_or_else(|| {
        Error::msg("board has no Edge.Cuts outline; cannot rasterize without a bounding box")
    })
}

/// Compute the aspect-preserving, centred transform for a board.
pub fn mapping(board: &Board) -> Result<(f64, (f64, f64))> {
    let outline = outline_of(board)?;
    if outline.w <= 0.0 || outline.h <= 0.0 {
        return Err(Error::msg(format!(
            "board outline has zero area ({}x{} mm)",
            outline.w, outline.h
        )));
    }
    // Note: `Rect.x/y` is the outline's board-space origin; callers pass
    // absolute board coordinates, so the offset absorbs the origin.
    let scale = CONTENT_PX / outline.w.max(outline.h);
    let w_px = outline.w * scale;
    let h_px = outline.h * scale;
    let offset = (
        (GRID_SIZE as f64 - w_px) / 2.0 - outline.x * scale,
        (GRID_SIZE as f64 - h_px) / 2.0 - outline.y * scale,
    );
    Ok((scale, offset))
}

fn mapping_struct(board: &Board) -> Result<Mapping> {
    let (scale, offset) = mapping(board)?;
    Ok(Mapping { scale, offset })
}

/// Input tensor `(3, 256, 256)`: pads/obstacles, ratsnest density, keepout.
pub fn board_to_input(board: &Board) -> Result<Array3<f32>> {
    let outline = outline_of(board)?;
    let m = mapping_struct(board)?;
    let mut x = Array3::<f32>::zeros((3, GRID_SIZE, GRID_SIZE));

    // Channel 2: keepout outside the outline.
    for gy in 0..GRID_SIZE {
        for gx in 0..GRID_SIZE {
            let (xmm, ymm) = (
                (gx as f64 + 0.5 - m.offset.0) / m.scale,
                (gy as f64 + 0.5 - m.offset.1) / m.scale,
            );
            if !outline.contains((xmm, ymm)) {
                x[[2, gy, gx]] = 1.0;
            }
        }
    }

    // Channel 0: pads (and their pad-extent footprint).
    for fp in &board.footprints {
        for pad in &fp.pads {
            paint_rect(
                &mut x,
                0,
                &m,
                Rect {
                    x: pad.pos.0 - pad.size.0 / 2.0,
                    y: pad.pos.1 - pad.size.1 / 2.0,
                    w: pad.size.0,
                    h: pad.size.1,
                },
                1.0,
                false,
            );
        }
    }

    // Channel 1: ratsnest density, one contribution per signal net.
    let four_layer = board_has_planes(board);
    for net in &board.nets {
        if net.id == 0 || net.name.is_empty() {
            continue;
        }
        if four_layer && is_power_net(&net.name) {
            continue;
        }
        let mut points: Vec<(f64, f64)> = Vec::new();
        for fp in &board.footprints {
            for pad in &fp.pads {
                if pad.net_id == net.id {
                    points.push(pad.pos);
                }
            }
        }
        if points.len() < 2 {
            continue;
        }
        let (min_x, max_x) = min_max(points.iter().map(|p| p.0));
        let (min_y, max_y) = min_max(points.iter().map(|p| p.1));
        paint_rect(
            &mut x,
            1,
            &m,
            Rect {
                x: min_x.min(max_x),
                y: min_y.min(max_y),
                w: (max_x - min_x).abs(),
                h: (max_y - min_y).abs(),
            },
            0.1,
            true,
        );
    }

    Ok(x)
}

/// Target tensor `(1, 256, 256)`: where copper actually is.
pub fn board_to_target(board: &Board) -> Result<Array3<f32>> {
    let _ = outline_of(board)?;
    let m = mapping_struct(board)?;
    let mut y = Array3::<f32>::zeros((1, GRID_SIZE, GRID_SIZE));

    for seg in &board.segments {
        raster_line(&mut y, 0, &m, seg.start, seg.end, 1.0);
    }
    for via in &board.vias {
        paint_circle(&mut y, 0, &m, via.at, via.size / 2.0, 1.0);
    }

    Ok(y)
}

fn board_has_planes(board: &Board) -> bool {
    // We do not parse the layer table into the model yet; treat any board whose
    // outline came from a 4-layer file as having planes when a power net exists.
    board.nets.iter().filter(|n| is_power_net(&n.name)).count() >= 2
}

fn is_power_net(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    POWER_NET_NAMES.iter().any(|p| upper == *p)
}

fn min_max(values: impl Iterator<Item = f64>) -> (f64, f64) {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for v in values {
        min = min.min(v);
        max = max.max(v);
    }
    (min, max)
}

fn paint_rect(
    tensor: &mut Array3<f32>,
    channel: usize,
    m: &Mapping,
    rect: Rect,
    value: f32,
    accumulate: bool,
) {
    let (x0, y0) = m.to_px((rect.x, rect.y));
    let (x1, y1) = m.to_px((rect.x + rect.w, rect.y + rect.h));
    let gx0 = x0.floor().max(0.0) as usize;
    let gy0 = y0.floor().max(0.0) as usize;
    let gx1 = (x1.ceil() as usize).min(GRID_SIZE);
    let gy1 = (y1.ceil() as usize).min(GRID_SIZE);
    for gy in gy0..gy1 {
        for gx in gx0..gx1 {
            let cell = &mut tensor[[channel, gy, gx]];
            *cell = if accumulate {
                (*cell + value).min(1.0)
            } else {
                value
            };
        }
    }
}

fn paint_circle(
    tensor: &mut Array3<f32>,
    channel: usize,
    m: &Mapping,
    at: (f64, f64),
    radius_mm: f64,
    value: f32,
) {
    let radius_px = (radius_mm * m.scale).max(0.5);
    let (cx, cy) = m.to_px(at);
    let gx0 = (cx - radius_px).floor().max(0.0) as usize;
    let gy0 = (cy - radius_px).floor().max(0.0) as usize;
    let gx1 = ((cx + radius_px).ceil() as usize).min(GRID_SIZE);
    let gy1 = ((cy + radius_px).ceil() as usize).min(GRID_SIZE);
    for gy in gy0..gy1 {
        for gx in gx0..gx1 {
            let dx = gx as f64 + 0.5 - cx;
            let dy = gy as f64 + 0.5 - cy;
            if (dx * dx + dy * dy).sqrt() <= radius_px {
                tensor[[channel, gy, gx]] = tensor[[channel, gy, gx]].max(value);
            }
        }
    }
}

fn raster_line(
    tensor: &mut Array3<f32>,
    channel: usize,
    m: &Mapping,
    start: (f64, f64),
    end: (f64, f64),
    value: f32,
) {
    let (x0, y0) = m.to_px(start);
    let (x1, y1) = m.to_px(end);
    let steps = ((x1 - x0).abs().max((y1 - y0).abs()).ceil() as usize).max(1);
    for step in 0..=steps {
        let t = step as f64 / steps as f64;
        let px = x0 + (x1 - x0) * t;
        let py = y0 + (y1 - y0) * t;
        if px < 0.0 || py < 0.0 {
            continue;
        }
        let (gx, gy) = (px as usize, py as usize);
        if gx < GRID_SIZE && gy < GRID_SIZE {
            let cell = &mut tensor[[channel, gy, gx]];
            *cell = (*cell + value).min(1.0);
        }
    }
}
