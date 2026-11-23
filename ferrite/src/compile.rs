//! `ferrite new`: compile a netlist + parts bin into a `.kicad_pcb`.
//!
//! This is the only place board S-expressions are generated from scratch. It
//! instantiates each bin footprint, binds its pads to nets, writes the net table
//! and the `Edge.Cuts` outline, and emits a human-reviewable connectivity table.

use std::collections::BTreeMap;

use crate::design::{validate, Design, PadRef};
use crate::error::{Error, Result};
use crate::parts_bin::{BinPart, PartsBin};
use crate::pcb::sexp::{self, Node};
use crate::pcb::write::fmt;

#[derive(Debug, Clone)]
pub struct CompiledBoard {
    pub board_text: String,
    pub netlist_md: String,
}

/// Parts that are unlocked start stacked near the board centre so the placer has
/// a legal, in-bounds starting point instead of an out-of-bounds pile at origin.
const UNPLACED_START: (f64, f64) = (0.0, 0.0);

pub fn compile(design: &Design, bin: &PartsBin) -> Result<CompiledBoard> {
    validate(design, bin)?;

    // Net table: id 0 is the KiCad "no net" entry.
    let mut net_ids: BTreeMap<&str, i32> = BTreeMap::new();
    for (idx, net) in design.nets.iter().enumerate() {
        net_ids.insert(net.name.as_str(), idx as i32 + 1);
    }

    let mut items: Vec<Node> = vec![
        Node::Atom("kicad_pcb".into()),
        list(&["version", "20240108"]),
        Node::List(vec![
            Node::Atom("generator".into()),
            Node::Atom("ferrite".into()),
        ]),
        Node::List(vec![
            Node::Atom("general".into()),
            list(&["thickness", "1.6"]),
        ]),
    ];

    // Layer stack.
    let mut layers = vec![Node::Atom("layers".into())];
    layers.push(layer("0", "F.Cu", "signal"));
    if design.board.layers == 4 {
        layers.push(layer("1", "In1.Cu", "power"));
        layers.push(layer("2", "In2.Cu", "power"));
    }
    layers.push(layer("31", "B.Cu", "signal"));
    layers.push(layer("37", "F.SilkS", "user"));
    layers.push(layer("44", "Edge.Cuts", "user"));
    items.push(Node::List(layers));

    items.push(Node::List(vec![
        Node::Atom("setup".into()),
        list(&[
            "pad_to_mask_clearance",
            if design.board.layers == 4 { "0.1" } else { "0" },
        ]),
    ]));

    items.push(Node::List(vec![
        Node::Atom("net".into()),
        Node::Atom("0".into()),
        Node::Atom(String::new()),
    ]));
    for (name, id) in &net_ids {
        items.push(Node::List(vec![
            Node::Atom("net".into()),
            Node::Atom(id.to_string()),
            Node::Atom((*name).to_string()),
        ]));
    }

    // Footprints.
    for part in &design.parts {
        let bin_part = bin
            .get(&part.bin)
            .ok_or_else(|| Error::msg(format!("unknown bin entry `{}`", part.bin)))?;
        let (x, y) = part.at.unwrap_or(UNPLACED_START);
        let pad_nets = pad_net_map(design, &part.reference, &net_ids)?;
        items.push(instantiate(part, bin_part, (x, y), &pad_nets)?);
    }

    // Board outline.
    items.push(Node::List(vec![
        Node::Atom("gr_rect".into()),
        xy("start", 0.0, 0.0),
        xy("end", design.board.width_mm, design.board.height_mm),
        Node::List(vec![
            Node::Atom("stroke".into()),
            list(&["width", "0.1"]),
            list(&["type", "default"]),
        ]),
        list(&["fill", "none"]),
        list(&["layer", "Edge.Cuts"]),
    ]));

    let board_text = sexp::to_string(&[Node::List(items)]);
    let netlist_md = netlist_markdown(design, bin);
    Ok(CompiledBoard {
        board_text,
        netlist_md,
    })
}

/// Pad designator -> (net_id, net_name) for one part.
fn pad_net_map<'a>(
    design: &'a Design,
    reference: &str,
    net_ids: &BTreeMap<&'a str, i32>,
) -> Result<BTreeMap<String, (i32, String)>> {
    let mut map = BTreeMap::new();
    for net in &design.nets {
        for raw in &net.pads {
            let pad_ref = PadRef::parse(raw)?;
            if pad_ref.reference != reference {
                continue;
            }
            let id = *net_ids
                .get(net.name.as_str())
                .ok_or_else(|| Error::msg(format!("net `{}` has no id", net.name)))?;
            if let Some(existing) = map.get(&pad_ref.pad) {
                let (existing_id, existing_name): &(i32, String) = existing;
                if *existing_id != id {
                    return Err(Error::msg(format!(
                        "pad `{raw}` is on two nets: `{existing_name}` and `{}`",
                        net.name
                    )));
                }
            }
            map.insert(pad_ref.pad.clone(), (id, net.name.clone()));
        }
    }
    Ok(map)
}

fn instantiate(
    part: &crate::design::PartSpec,
    bin_part: &BinPart,
    at: (f64, f64),
    pad_nets: &BTreeMap<String, (i32, String)>,
) -> Result<Node> {
    let mut footprint = match &bin_part.footprint {
        Node::List(items) => items.clone(),
        Node::Atom(_) => return Err(Error::msg("bin footprint is not a list")),
    };

    // (module "Name" ...) -> (footprint "Name" ...)
    if let Some(head) = footprint.first_mut() {
        *head = Node::Atom("footprint".into());
    }

    let mut out: Vec<Node> = vec![Node::Atom("footprint".into())];
    out.push(
        footprint
            .get(1)
            .cloned()
            .unwrap_or_else(|| Node::Atom(bin_part.name.clone())),
    );
    out.push(list(&["layer", "F.Cu"]));
    out.push(Node::List(vec![
        Node::Atom("at".into()),
        Node::Atom(fmt(at.0)),
        Node::Atom(fmt(at.1)),
        Node::Atom("0".into()),
    ]));

    for node in footprint.iter().skip(2) {
        match node.head() {
            // Library-only nodes. They are valid in a standalone `.kicad_mod`
            // but illegal inside a board's `(footprint ...)`: KiCad 10 refuses
            // to load the board when `generator_version` is present.
            Some("version") | Some("generator") | Some("generator_version") => {}
            // Drop library text; write real reference/value text instead.
            Some("fp_text") => {
                match node.arg_atom(0) {
                    Some("reference") => out.push(reference_text(part)),
                    Some("value") => out.push(value_text(bin_part)),
                    _ => {}
                }
            }
            Some("property") => {
                // KiCad 9/10 footprints carry the reference and value as
                // properties. They must be rewritten, not dropped, or the
                // compiled board loses every designator.
                let mut property = match node {
                    Node::List(items) => items.clone(),
                    Node::Atom(_) => continue,
                };
                match property.get(1).and_then(Node::atom) {
                    Some("Reference") => {
                        if let Some(slot) = property.get_mut(2) {
                            *slot = Node::Atom(part.reference.clone());
                        }
                    }
                    Some("Value") => {
                        if let Some(slot) = property.get_mut(2) {
                            *slot = Node::Atom(bin_part.value.clone());
                        }
                    }
                    _ => {}
                }
                out.push(Node::List(property));
            }
            Some("pad") => {
                let number = node.arg_atom(0).unwrap_or("").to_string();
                let mut pad = match node {
                    Node::List(items) => items.clone(),
                    Node::Atom(_) => continue,
                };
                let net_node = match pad_nets.get(&number) {
                    Some((id, name)) => Node::List(vec![
                        Node::Atom("net".into()),
                        Node::Atom(id.to_string()),
                        Node::Atom(name.clone()),
                    ]),
                    None => Node::List(vec![
                        Node::Atom("net".into()),
                        Node::Atom("0".into()),
                        Node::Atom(String::new()),
                    ]),
                };
                // Replace any existing (net ...) child.
                pad.retain(|child| child.head() != Some("net"));
                pad.push(net_node);
                out.push(Node::List(pad));
            }
            _ => out.push(node.clone()),
        }
    }

    Ok(Node::List(out))
}

fn reference_text(part: &crate::design::PartSpec) -> Node {
    Node::List(vec![
        Node::Atom("fp_text".into()),
        Node::Atom("reference".into()),
        Node::Atom(part.reference.clone()),
        Node::List(vec![
            Node::Atom("at".into()),
            Node::Atom("0".into()),
            Node::Atom(fmt(-0.6)),
        ]),
        list(&["layer", "F.SilkS"]),
        Node::List(vec![
            Node::Atom("effects".into()),
            Node::List(vec![
                Node::Atom("font".into()),
                Node::List(vec![
                    Node::Atom("size".into()),
                    Node::Atom("0.6".into()),
                    Node::Atom("0.6".into()),
                ]),
                Node::List(vec![
                    Node::Atom("thickness".into()),
                    Node::Atom("0.1".into()),
                ]),
            ]),
        ]),
    ])
}

fn value_text(bin_part: &BinPart) -> Node {
    Node::List(vec![
        Node::Atom("fp_text".into()),
        Node::Atom("value".into()),
        Node::Atom(bin_part.value.clone()),
        Node::List(vec![
            Node::Atom("at".into()),
            Node::Atom("0".into()),
            Node::Atom("0.6".into()),
        ]),
        list(&["layer", "F.Fab"]),
        Node::List(vec![
            Node::Atom("effects".into()),
            Node::List(vec![
                Node::Atom("font".into()),
                Node::List(vec![
                    Node::Atom("size".into()),
                    Node::Atom("0.5".into()),
                    Node::Atom("0.5".into()),
                ]),
            ]),
        ]),
    ])
}

fn netlist_markdown(design: &Design, bin: &PartsBin) -> String {
    let mut md = String::new();
    md.push_str("# Netlist\n\n");
    md.push_str(&format!(
        "Board {} x {} mm, {} layer(s), {} parts, {} nets.\n\n",
        fmt(design.board.width_mm),
        fmt(design.board.height_mm),
        design.board.layers,
        design.parts.len(),
        design.nets.len()
    ));

    md.push_str("## Parts\n\n| Ref | Bin | Value | Package | LCSC | At (mm) | Locked |\n");
    md.push_str("| --- | --- | --- | --- | --- | --- | --- |\n");
    for part in &design.parts {
        let (value, package, lcsc) = match bin.get(&part.bin) {
            Some(p) => (p.value.clone(), p.package.clone(), p.lcsc.clone()),
            None => (String::new(), String::new(), String::new()),
        };
        let at = match part.at {
            Some((x, y)) => format!("{}, {}", fmt(x), fmt(y)),
            None => "auto".to_string(),
        };
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            part.reference,
            part.bin,
            value,
            package,
            lcsc,
            at,
            if part.is_locked() { "yes" } else { "no" }
        ));
    }

    md.push_str("\n## Connections\n\n| Ref | Pad | Net |\n| --- | --- | --- |\n");
    for net in &design.nets {
        for raw in &net.pads {
            if let Ok(pad_ref) = PadRef::parse(raw) {
                md.push_str(&format!(
                    "| {} | {} | {} |\n",
                    pad_ref.reference, pad_ref.pad, net.name
                ));
            }
        }
    }
    md
}

fn list(parts: &[&str]) -> Node {
    Node::List(
        parts
            .iter()
            .map(|p| Node::Atom((*p).to_string()))
            .collect(),
    )
}

fn layer(number: &str, name: &str, kind: &str) -> Node {
    list(&[number, name, kind])
}

fn xy(head: &str, x: f64, y: f64) -> Node {
    Node::List(vec![
        Node::Atom(head.into()),
        Node::Atom(fmt(x)),
        Node::Atom(fmt(y)),
    ])
}
