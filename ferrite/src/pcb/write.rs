//! Surgical edits to a parsed `.kicad_pcb` tree.
//!
//! Every function here mutates only the nodes it targets; everything else keeps
//! its original input text, so a round-trip never reformats the board.

use crate::error::{Error, Result};
use crate::pcb::model::{rotate, Segment, Via};
use crate::pcb::sexp::Node;

/// Set the `(at x y rot)` node of the footprint with reference designator `reference`.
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
    if let Ok(root) = root_mut(forms) {
        if let Node::List(items) = root {
            let before = items.len();
            items.retain(|n| {
                let head = n.head();
                !matches!(head, Some("segment") | Some("via"))
            });
            removed = before - items.len();
        }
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
        match pad.find_mut("net") {
            Some(slot) => *slot = net_node,
            None => {
                if let Node::List(items) = &mut *pad {
                    items.push(net_node);
                }
            }
        }
    }
    Ok(())
}

/// Rotate a footprint's pad offsets so the written file stays self-consistent.
pub fn rewrite_pad_offsets(forms: &mut [Node], reference: &str) -> Result<()> {
    let root = root_mut(forms)?;
    let footprint = find_footprint_mut(root, reference)
        .ok_or_else(|| Error::msg(format!("no footprint with reference `{reference}`")))?;
    let rot = footprint
        .find("at")
        .and_then(|at| at.arg_f64(2))
        .unwrap_or(0.0);
    if rot == 0.0 {
        return Ok(());
    }
    let pads = footprint.find_all_mut("pad");
    for pad in pads {
        let Some(at) = pad.find_mut("at") else {
            continue;
        };
        let x = at.arg_f64(0).unwrap_or(0.0);
        let y = at.arg_f64(1).unwrap_or(0.0);
        let (rx, ry) = rotate((x, y), -rot);
        *at = xy_list("at", (rx, ry));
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
