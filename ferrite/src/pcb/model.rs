//! Structured view of a `.kicad_pcb` board.

use crate::error::{Error, Result};
use crate::pcb::sexp::Node;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, (x, y): (f64, f64)) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pad {
    pub number: String,
    pub net_id: i32,
    /// Absolute board position (derived from `offset` and the footprint transform).
    pub pos: (f64, f64),
    /// Unrotated offset from the footprint origin, in millimetres.
    pub offset: (f64, f64),
    pub size: (f64, f64),
    pub layers: Vec<String>,
    /// True for `thru_hole` and `np_thru_hole` pads: they carry a drill, so
    /// KiCad checks copper against them with the board's hole clearance rather
    /// than the trace clearance.
    pub drilled: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Footprint {
    pub reference: String,
    pub at: (f64, f64),
    pub rot: f64,
    pub pads: Vec<Pad>,
    /// Courtyard rectangle in *local* footprint coordinates, before the
    /// footprint transform is applied.
    pub courtyard: Option<Rect>,
    /// KiCad's Do Not Populate flag (hand-soldered parts).
    pub dnp: bool,
    /// KiCad's lock flag; the placer leaves these footprints where they are.
    pub locked: bool,
}

impl Footprint {
    /// Move/rotate the footprint, keeping pad positions in sync.
    pub fn reposition(&mut self, at: (f64, f64), rot: f64) {
        self.at = at;
        self.rot = rot;
        for pad in &mut self.pads {
            let r = rotate(pad.offset, rot);
            pad.pos = (at.0 + r.0, at.1 + r.1);
        }
    }

    /// Bounding box of the footprint in board coordinates, from pads (expanded
    /// to pad extents) and courtyard when present.
    pub fn bounds(&self) -> Rect {
        if let Some(local) = self.courtyard {
            return transform_rect(local, self.at, self.rot);
        }
        if self.pads.is_empty() {
            return Rect {
                x: self.at.0,
                y: self.at.1,
                w: 0.0,
                h: 0.0,
            };
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for pad in &self.pads {
            min_x = min_x.min(pad.pos.0 - pad.size.0 / 2.0);
            max_x = max_x.max(pad.pos.0 + pad.size.0 / 2.0);
            min_y = min_y.min(pad.pos.1 - pad.size.1 / 2.0);
            max_y = max_y.max(pad.pos.1 + pad.size.1 / 2.0);
        }
        Rect {
            x: min_x,
            y: min_y,
            w: max_x - min_x,
            h: max_y - min_y,
        }
    }

    pub fn pad(&self, number: &str) -> Option<&Pad> {
        self.pads.iter().find(|p| p.number == number)
    }

    /// True when this footprint's pads are close enough that a 0.2 mm track
    /// with 0.2 mm clearance cannot escape between them.
    pub fn is_fine_pitch(&self) -> bool {
        let offsets: Vec<(f64, f64)> = self
            .pads
            .iter()
            .filter(|p| !p.number.is_empty())
            .map(|p| p.offset)
            .collect();
        fine_pitch_offsets(&offsets)
    }
}

/// Centre-to-centre distance below which a pad array needs neck-down.
pub const FINE_PITCH_MM: f64 = 0.55;

/// Shared yardstick between the writer (which emits the Fine netclass) and the
/// router (which uses the matching 0.15 mm rules).
pub fn fine_pitch_offsets(offsets: &[(f64, f64)]) -> bool {
    if offsets.len() < 4 {
        return false;
    }
    for i in 0..offsets.len() {
        for j in (i + 1)..offsets.len() {
            let d = ((offsets[i].0 - offsets[j].0).powi(2)
                + (offsets[i].1 - offsets[j].1).powi(2))
            .sqrt();
            if d > 1e-6 && d < FINE_PITCH_MM {
                return true;
            }
        }
    }
    false
}

/// Nets that touch a fine-pitch footprint and therefore need the Fine netclass.
pub fn fine_net_ids(board: &Board) -> std::collections::HashSet<i32> {
    let mut fine = std::collections::HashSet::new();
    for fp in &board.footprints {
        if fp.is_fine_pitch() {
            for pad in &fp.pads {
                if pad.net_id > 0 {
                    fine.insert(pad.net_id);
                }
            }
        }
    }
    fine
}

#[derive(Debug, Clone, PartialEq)]
pub struct Net {
    pub id: i32,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: (f64, f64),
    pub end: (f64, f64),
    pub width: f64,
    pub layer: String,
    pub net_id: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Via {
    pub at: (f64, f64),
    pub size: f64,
    pub drill: f64,
    pub net_id: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    /// Copper layer count (2 or 4), read from the `(layers ...)` table.
    pub layers: u8,
    pub outline: Option<Rect>,
    pub nets: Vec<Net>,
    pub footprints: Vec<Footprint>,
    pub segments: Vec<Segment>,
    pub vias: Vec<Via>,
    pub keepouts: Vec<Keepout>,
}

impl Default for Board {
    fn default() -> Self {
        Board {
            layers: 2,
            outline: None,
            nets: Vec::new(),
            footprints: Vec::new(),
            segments: Vec::new(),
            vias: Vec::new(),
            keepouts: Vec::new(),
        }
    }
}

/// A `(zone ... (keepout ...))` region: copper must not enter it.
#[derive(Debug, Clone, PartialEq)]
pub struct Keepout {
    pub layer: String,
    pub points: Vec<(f64, f64)>,
    pub tracks: bool,
    pub vias: bool,
}

/// Count the copper layers in a KiCad `(layers ...)` table.
fn parse_layer_count(root: &Node) -> u8 {
    let Some(layers) = root.find("layers") else {
        return 2;
    };
    let mut count = 0u8;
    for entry in layers.args() {
        // (0 "F.Cu" signal) / (31 "B.Cu" signal); the head is the layer number.
        let Some(name) = entry.arg_atom(0) else { continue };
        let is_copper = name == "F.Cu" || name == "B.Cu" || name.ends_with(".Cu");
        if is_copper {
            count += 1;
        }
    }
    if count == 0 {
        2
    } else {
        count
    }
}

pub fn net_name(board: &Board, id: i32) -> Option<&str> {
    board
        .nets
        .iter()
        .find(|n| n.id == id)
        .map(|n| n.name.as_str())
}

/// Rotate a relative offset by `rot` degrees, KiCad convention (y grows down,
/// positive rotation is counter-clockwise on screen).
pub fn rotate(offset: (f64, f64), rot: f64) -> (f64, f64) {
    let radians = rot.to_radians();
    let (sin, cos) = radians.sin_cos();
    (
        offset.0 * cos + offset.1 * sin,
        -offset.0 * sin + offset.1 * cos,
    )
}

pub fn parse_board(forms: &[Node]) -> Result<Board> {
    let root = forms
        .iter()
        .find(|f| f.head() == Some("kicad_pcb"))
        .ok_or_else(|| Error::msg("no `kicad_pcb` form found"))?;

    let mut board = Board {
        layers: parse_layer_count(root),
        ..Board::default()
    };

    for node in root.find_all("net") {
        let id = node
            .arg_i64(0)
            .ok_or_else(|| Error::msg("`net` without numeric id"))? as i32;
        let name = node.arg_atom(1).unwrap_or("").to_string();
        board.nets.push(Net { id, name });
    }

    if let Node::List(items) = root {
        for node in items {
            if matches!(node.head(), Some("footprint") | Some("module")) {
                board.footprints.push(parse_footprint(node)?);
            }
        }
    }

    for node in root.find_all("segment") {
        let start = parse_xy(node.find("start"), "segment start")?;
        let end = parse_xy(node.find("end"), "segment end")?;
        board.segments.push(Segment {
            start,
            end,
            width: node
                .find("width")
                .and_then(|w| w.arg_f64(0))
                .unwrap_or(0.25),
            layer: node
                .find("layer")
                .and_then(|l| l.arg_atom(0))
                .unwrap_or("F.Cu")
                .to_string(),
            net_id: node.find("net").and_then(|n| n.arg_i64(0)).unwrap_or(0) as i32,
        });
    }

    for node in root.find_all("via") {
        board.vias.push(Via {
            at: parse_xy(node.find("at"), "via at")?,
            size: node.find("size").and_then(|s| s.arg_f64(0)).unwrap_or(0.6),
            drill: node.find("drill").and_then(|d| d.arg_f64(0)).unwrap_or(0.3),
            net_id: node.find("net").and_then(|n| n.arg_i64(0)).unwrap_or(0) as i32,
        });
    }

    board.outline = parse_outline(root)?;
    board.keepouts = parse_keepouts(root);
    Ok(board)
}

fn parse_footprint(node: &Node) -> Result<Footprint> {
    let reference = node
        .find_all("fp_text")
        .into_iter()
        .find(|t| t.arg_atom(0) == Some("reference"))
        .and_then(|t| t.arg_atom(1))
        .or_else(|| {
            node.find_all("property")
                .into_iter()
                .find(|p| p.arg_atom(0) == Some("Reference"))
                .and_then(|p| p.arg_atom(1))
        })
        .ok_or_else(|| Error::msg("footprint without a reference designator"))?
        .to_string();

    let at_node = node
        .find("at")
        .ok_or_else(|| Error::msg(format!("footprint {reference} has no `at`")))?;
    let at = (
        at_node
            .arg_f64(0)
            .ok_or_else(|| Error::msg(format!("footprint {reference} has a bad x")))?,
        at_node
            .arg_f64(1)
            .ok_or_else(|| Error::msg(format!("footprint {reference} has a bad y")))?,
    );
    let rot = at_node.arg_f64(2).unwrap_or(0.0);

    let mut pads = Vec::new();
    for pad_node in node.find_all("pad") {
        let number = pad_node.arg_atom(0).unwrap_or("").to_string();
        let rel = parse_xy(pad_node.find("at"), "pad at").unwrap_or((0.0, 0.0));
        let rotated = rotate(rel, rot);
        let size = pad_node
            .find("size")
            .map(|s| (s.arg_f64(0).unwrap_or(0.0), s.arg_f64(1).unwrap_or(0.0)))
            .unwrap_or((0.0, 0.0));
        let layers = pad_node
            .find("layers")
            .map(|l| {
                l.args()
                    .iter()
                    .filter_map(|a| a.atom().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let net_id = pad_node.find("net").and_then(|n| n.arg_i64(0)).unwrap_or(0) as i32;
        let drilled = matches!(
            pad_node.arg_atom(1),
            Some("thru_hole") | Some("np_thru_hole")
        );
        pads.push(Pad {
            number,
            net_id,
            pos: (at.0 + rotated.0, at.1 + rotated.1),
            offset: rel,
            size,
            layers,
            drilled,
        });
    }

    Ok(Footprint {
        reference,
        at,
        rot,
        pads,
        courtyard: parse_courtyard(node),
        dnp: node
            .find_all("attr")
            .iter()
            .any(|a| a.args().iter().filter_map(Node::atom).any(|x| x == "dnp")),
        locked: node.find("locked").and_then(|n| n.arg_atom(0)) == Some("yes"),
    })
}

fn parse_courtyard(node: &Node) -> Option<Rect> {
    let mut extents: Option<(f64, f64, f64, f64)> = None;

    // Courtyards appear as either an `fp_rect` or four `fp_line` edges.
    for shape in node
        .find_all("fp_line")
        .into_iter()
        .chain(node.find_all("fp_rect"))
    {
        let Some(layer) = shape.find("layer").and_then(|l| l.arg_atom(0)) else {
            continue;
        };
        if layer != "F.CrtYd" && layer != "B.CrtYd" {
            continue;
        }
        let (Ok(start), Ok(end)) = (
            parse_xy(shape.find("start"), "courtyard start"),
            parse_xy(shape.find("end"), "courtyard end"),
        ) else {
            continue;
        };
        for (x, y) in [start, end] {
            extents = Some(match extents {
                None => (x, y, x, y),
                Some((min_x, min_y, max_x, max_y)) => {
                    (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y))
                }
            });
        }
    }

    extents.map(|(min_x, min_y, max_x, max_y)| Rect {
        x: min_x,
        y: min_y,
        w: max_x - min_x,
        h: max_y - min_y,
    })
}

/// Rotate and translate a local rectangle into board coordinates.
pub fn transform_rect(local: Rect, at: (f64, f64), rot: f64) -> Rect {
    let corners = [
        (local.x, local.y),
        (local.x + local.w, local.y),
        (local.x, local.y + local.h),
        (local.x + local.w, local.y + local.h),
    ];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for corner in corners {
        let r = rotate(corner, rot);
        let (x, y) = (at.0 + r.0, at.1 + r.1);
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    Rect {
        x: min_x,
        y: min_y,
        w: max_x - min_x,
        h: max_y - min_y,
    }
}

fn parse_keepouts(root: &Node) -> Vec<Keepout> {
    let mut keepouts = Vec::new();
    for zone in root.find_all("zone") {
        let Some(keepout) = zone.find("keepout") else {
            continue;
        };
        let layer = zone
            .find("layer")
            .and_then(|l| l.arg_atom(0))
            .unwrap_or("")
            .to_string();
        if layer.is_empty() || !layer.ends_with(".Cu") {
            continue;
        }
        let forbids = |name: &str| {
            keepout
                .find(name)
                .and_then(|n| n.arg_atom(0))
                .is_some_and(|v| v == "not_allowed")
        };
        let tracks = forbids("tracks");
        let vias = forbids("vias");
        if !tracks && !vias {
            continue;
        }
        let points = zone
            .find("polygon")
            .and_then(|p| p.find("pts"))
            .map(|pts| {
                pts.args()
                    .iter()
                    .filter_map(|p| Some((p.arg_f64(0)?, p.arg_f64(1)?)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if points.len() < 3 {
            continue;
        }
        keepouts.push(Keepout { layer, points, tracks, vias });
    }
    keepouts
}

fn parse_outline(root: &Node) -> Result<Option<Rect>> {
    let mut extents: Option<(f64, f64, f64, f64)> = None;
    let mut include = |x: f64, y: f64| {
        extents = Some(match extents {
            None => (x, y, x, y),
            Some((min_x, min_y, max_x, max_y)) => {
                (min_x.min(x), min_y.min(y), max_x.max(x), max_y.max(y))
            }
        });
    };

    for key in ["gr_line", "gr_rect", "gr_arc", "gr_poly", "gr_circle"] {
        for node in root.find_all(key) {
            let on_edge = node
                .find("layer")
                .and_then(|l| l.arg_atom(0))
                .map(|l| l == "Edge.Cuts")
                .unwrap_or(false);
            if !on_edge {
                continue;
            }
            for point_key in ["start", "end", "center", "mid"] {
                if let Some(p) = node.find(point_key) {
                    if let (Some(x), Some(y)) = (p.arg_f64(0), p.arg_f64(1)) {
                        include(x, y);
                    }
                }
            }
            if let Some(poly) = node.find("pts") {
                for pt in poly.find_all("xy") {
                    if let (Some(x), Some(y)) = (pt.arg_f64(0), pt.arg_f64(1)) {
                        include(x, y);
                    }
                }
            }
        }
    }

    Ok(extents.map(|(min_x, min_y, max_x, max_y)| Rect {
        x: min_x,
        y: min_y,
        w: max_x - min_x,
        h: max_y - min_y,
    }))
}

fn parse_xy(node: Option<&Node>, what: &str) -> Result<(f64, f64)> {
    let node = node.ok_or_else(|| Error::msg(format!("missing {what}")))?;
    let x = node
        .arg_f64(0)
        .ok_or_else(|| Error::msg(format!("{what}: bad x")))?;
    let y = node
        .arg_f64(1)
        .ok_or_else(|| Error::msg(format!("{what}: bad y")))?;
    Ok((x, y))
}
