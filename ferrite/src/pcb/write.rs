//! Surgical edits to a parsed `.kicad_pcb` tree.
//!
//! Every function here mutates only the nodes it targets; everything else keeps
//! its original input text, so a round-trip never reformats the board.

use crate::error::{Error, Result};
use crate::pcb::model::{Segment, Via};
use crate::pcb::sexp::Node;

/// Set the `(at x y rot)` node of the footprint with reference designator `reference`.
///
/// KiCad stores each pad's angle as an absolute board angle, while its `(at dx
/// dy)` offset stays local to the footprint. Rotating a footprint therefore
/// has to shift every pad's angle by the same delta; otherwise KiCad rotates
/// the pad positions but leaves the copper shapes unrotated.
pub fn set_footprint_at(
    forms: &mut [Node],
    reference: &str,
    x: f64,
    y: f64,
    rot: f64,
) -> Result<()> {
    let root = root_mut(forms)?;
    let footprint = find_footprint_mut(root, reference)
        .ok_or_else(|| Error::msg(format!("no footprint with reference `{reference}`")))?;

    let old_rot = footprint
        .find("at")
        .and_then(|at| at.arg_f64(2))
        .unwrap_or(0.0);
    let delta = rot - old_rot;
    if delta != 0.0 {
        for pad in footprint.find_all_mut("pad") {
            let Some(at) = pad.find_mut("at") else {
                continue;
            };
            let px = at.arg_f64(0).unwrap_or(0.0);
            let py = at.arg_f64(1).unwrap_or(0.0);
            let pa = at.arg_f64(2).unwrap_or(0.0);
            *at = Node::List(vec![
                Node::Atom("at".into()),
                Node::Atom(fmt(px)),
                Node::Atom(fmt(py)),
                Node::Atom(fmt((pa + delta).rem_euclid(360.0))),
            ]);
        }
    }

    let at = Node::List(vec![
        Node::Atom("at".into()),
        Node::Atom(fmt(x)),
        Node::Atom(fmt(y)),
        Node::Atom(fmt(rot)),
    ]);

    match footprint.find_mut("at") {
        Some(slot) => *slot = at,
        None => match footprint {
            Node::List(items) => items.push(at),
            Node::Atom(_) => unreachable!(),
        },
    }
    Ok(())
}

/// Append a `(segment ...)` form.
pub fn append_segment(forms: &mut [Node], seg: &Segment) -> Result<()> {
    let node = Node::List(vec![
        Node::Atom("segment".into()),
        xy_list("start", seg.start),
        xy_list("end", seg.end),
        Node::List(vec![
            Node::Atom("width".into()),
            Node::Atom(fmt(seg.width)),
        ]),
        Node::List(vec![
            Node::Atom("layer".into()),
            Node::Atom(seg.layer.clone()),
        ]),
        Node::List(vec![
            Node::Atom("net".into()),
            Node::Atom(seg.net_id.to_string()),
        ]),
    ]);
    push_top_level(forms, node)?;
    Ok(())
}

/// Append a `(via ...)` form.
pub fn append_via(forms: &mut [Node], via: &Via) -> Result<()> {
    let node = Node::List(vec![
        Node::Atom("via".into()),
        xy_list("at", via.at),
        Node::List(vec![
            Node::Atom("size".into()),
            Node::Atom(fmt(via.size)),
        ]),
        Node::List(vec![
            Node::Atom("drill".into()),
            Node::Atom(fmt(via.drill)),
        ]),
        Node::List(vec![
            Node::Atom("layers".into()),
            Node::Atom("F.Cu".into()),
            Node::Atom("B.Cu".into()),
        ]),
        Node::List(vec![
            Node::Atom("net".into()),
            Node::Atom(via.net_id.to_string()),
        ]),
    ]);
    push_top_level(forms, node)?;
    Ok(())
}

/// Remove every top-level `(segment ...)` and `(via ...)`; returns how many were removed.
pub fn strip_routing(forms: &mut [Node]) -> usize {
    let mut removed = 0;
    if let Ok(Node::List(items)) = root_mut(forms) {
        let before = items.len();
        items.retain(|n| !matches!(n.head(), Some("segment") | Some("via")));
        removed = before - items.len();
    }
    removed
}

/// Translate a footprint by a relative delta, preserving its rotation.
pub fn translate_footprint(forms: &mut [Node], reference: &str, dx: f64, dy: f64) -> Result<()> {
    let root = root_mut(forms)?;
    let footprint = find_footprint_mut(root, reference)
        .ok_or_else(|| Error::msg(format!("no footprint with reference `{reference}`")))?;
    let at = footprint
        .find_mut("at")
        .ok_or_else(|| Error::msg(format!("footprint `{reference}` has no `at`")))?;
    let x = at.arg_f64(0).unwrap_or(0.0) + dx;
    let y = at.arg_f64(1).unwrap_or(0.0) + dy;
    let rot = at.arg_f64(2).unwrap_or(0.0);
    *at = Node::List(vec![
        Node::Atom("at".into()),
        Node::Atom(fmt(x)),
        Node::Atom(fmt(y)),
        Node::Atom(fmt(rot)),
    ]);
    Ok(())
}

/// Rewrite a footprint's pad `(net id "name")` bindings.
///
/// `bindings` maps pad designator to `(net_id, net_name)`.
pub fn bind_pads(
    forms: &mut [Node],
    reference: &str,
    bindings: &[(String, i32, String)],
) -> Result<()> {
    let root = root_mut(forms)?;
    let footprint = find_footprint_mut(root, reference)
        .ok_or_else(|| Error::msg(format!("no footprint with reference `{reference}`")))?;
    let pads = footprint.find_all_mut("pad");
    for pad in pads {
        let number = pad.arg_atom(0).unwrap_or("").to_string();
        let Some((_, net_id, net_name)) = bindings.iter().find(|(n, _, _)| *n == number) else {
            continue;
        };
        let net_node = Node::List(vec![
            Node::Atom("net".into()),
            Node::Atom(net_id.to_string()),
            Node::Atom(net_name.clone()),
        ]);
        if let Some(slot) = pad.find_mut("net") {
            *slot = net_node;
        } else if let Node::List(items) = pad {
            items.push(net_node);
        }
    }
    Ok(())
}

fn push_top_level(forms: &mut [Node], node: Node) -> Result<()> {
    match root_mut(forms)? {
        Node::List(items) => {
            items.push(node);
            Ok(())
        }
        Node::Atom(_) => Err(Error::msg("`kicad_pcb` root is not a list")),
    }
}

fn root_mut(forms: &mut [Node]) -> Result<&mut Node> {
    forms
        .iter_mut()
        .find(|f| f.head() == Some("kicad_pcb"))
        .ok_or_else(|| Error::msg("no `kicad_pcb` form found"))
}

fn find_footprint_mut<'a>(root: &'a mut Node, reference: &str) -> Option<&'a mut Node> {
    let items = match root {
        Node::List(items) => items,
        Node::Atom(_) => return None,
    };
    items.iter_mut().find(|node| {
        node.head() == Some("footprint") && footprint_reference(node) == Some(reference)
    })
}

fn footprint_reference(node: &Node) -> Option<&str> {
    node.find_all("fp_text")
        .into_iter()
        .find(|t| t.arg_atom(0) == Some("reference"))
        .and_then(|t| t.arg_atom(1))
        .or_else(|| {
            node.find_all("property")
                .into_iter()
                .find(|p| p.arg_atom(0) == Some("Reference"))
                .and_then(|p| p.arg_atom(1))
        })
}

fn xy_list(head: &str, (x, y): (f64, f64)) -> Node {
    Node::List(vec![
        Node::Atom(head.into()),
        Node::Atom(fmt(x)),
        Node::Atom(fmt(y)),
    ])
}

/// Format a coordinate the way KiCad does: no trailing `.0`, at most 6 decimals.
/// Build a `(net_class ...)` node with the given rules and net assignments.
pub fn net_class(name: &str, clearance: f64, trace: f64, nets: &[String]) -> Node {
    let mut items = vec![
        Node::Atom("net_class".into()),
        Node::Atom(name.into()),
        Node::Atom(String::new()),
        Node::List(vec![
            Node::Atom("clearance".into()),
            Node::Atom(fmt(clearance)),
        ]),
        Node::List(vec![
            Node::Atom("trace_width".into()),
            Node::Atom(fmt(trace)),
        ]),
        Node::List(vec![Node::Atom("via_dia".into()), Node::Atom("0.5".into())]),
        Node::List(vec![Node::Atom("via_drill".into()), Node::Atom("0.3".into())]),
        Node::List(vec![Node::Atom("uvia_dia".into()), Node::Atom("0.3".into())]),
        Node::List(vec![Node::Atom("uvia_drill".into()), Node::Atom("0.1".into())]),
    ];
    for net in nets {
        items.push(Node::List(vec![
            Node::Atom("add_net".into()),
            Node::Atom(net.clone()),
        ]));
    }
    Node::List(items)
}

/// Replace the board's netclasses with ferrite's Default/Fine partition.
///
/// This keeps KiCad's DRC rules in lockstep with the router: fine-pitch nets
/// use the documented 0.15 mm neck-down, all others stay at 0.2 mm. It applies
/// to boards ferrite did not generate (the routing benchmark), where the input
/// file may have no netclass at all.
pub fn apply_netclasses(forms: &mut [Node], board: &crate::pcb::model::Board) -> Result<()> {
    let fine = crate::pcb::model::fine_net_ids(board);
    let root = root_mut(forms)?;
    let Node::List(items) = root else {
        return Err(Error::msg("`kicad_pcb` root is not a list"));
    };
    items.retain(|node| {
        node.head() != Some("net_class") && node.head() != Some("netclass")
    });
    let mut default_nets = Vec::new();
    let mut fine_nets = Vec::new();
    for net in &board.nets {
        if net.id == 0 || net.name.is_empty() {
            continue;
        }
        if fine.contains(&net.id) {
            fine_nets.push(net.name.clone());
        } else {
            default_nets.push(net.name.clone());
        }
    }
    let classes = vec![
        net_class("Default", 0.2, 0.2, &default_nets),
        net_class("Fine", 0.15, 0.15, &fine_nets),
    ];
    let insert_at = items
        .iter()
        .position(|node| matches!(node.head(), Some("footprint") | Some("module")))
        .unwrap_or(items.len());
    for (offset, class) in classes.into_iter().enumerate() {
        items.insert(insert_at + offset, class);
    }
    Ok(())
}

pub fn fmt(v: f64) -> String {
    let rounded = (v * 1_000_000.0).round() / 1_000_000.0;
    if (rounded - rounded.trunc()).abs() < f64::EPSILON {
        format!("{}", rounded as i64)
    } else {
        let mut s = format!("{rounded:.6}");
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
        s
    }
}
