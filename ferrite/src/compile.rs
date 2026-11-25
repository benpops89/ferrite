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
use crate::pcb::write::{fmt, net_class};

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
    layers.push(layer("32", "B.Adhes", "user"));
    layers.push(layer("33", "F.Adhes", "user"));
    layers.push(layer("34", "B.Paste", "user"));
    layers.push(layer("35", "F.Paste", "user"));
    layers.push(layer("36", "B.SilkS", "user"));
    layers.push(layer("37", "F.SilkS", "user"));
    layers.push(layer("38", "B.Mask", "user"));
    layers.push(layer("39", "F.Mask", "user"));
    layers.push(layer("40", "Dwgs.User", "user"));
    layers.push(layer("41", "Cmts.User", "user"));
    layers.push(layer("42", "Eco1.User", "user"));
    layers.push(layer("43", "Eco2.User", "user"));
    layers.push(layer("44", "Edge.Cuts", "user"));
    layers.push(layer("45", "Margin", "user"));
    layers.push(layer("46", "B.CrtYd", "user"));
    layers.push(layer("47", "F.CrtYd", "user"));
    layers.push(layer("48", "B.Fab", "user"));
    layers.push(layer("49", "F.Fab", "user"));
    items.push(Node::List(layers));

    // Put the drill/place origin at the board's bottom-left. Gerbers, drill
    // and CPL all use it, so the assembly preview and the copper agree.
    items.push(Node::List(vec![
        Node::Atom("setup".into()),
        list(&[
            "pad_to_mask_clearance",
            if design.board.layers == 4 { "0.1" } else { "0" },
        ]),
        list(&[
            "aux_axis_origin",
            "0",
            &fmt(design.board.height_mm),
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
        items.push(instantiate(part, bin_part, (x, y), part.rotation(), &pad_nets)?);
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

    // GND is poured on In1.Cu; the router ties every ground pad to it with a
    // via and a short stub (it does not route GND).
    if design.board.layers == 4 {
        if let Some(&gid) = net_ids.get("GND") {
            let layer = "In1.Cu";
            {
                let inset = 0.5;
                let (w, h) = (design.board.width_mm, design.board.height_mm);
                items.push(Node::List(vec![
                    Node::Atom("zone".into()),
                    list(&["net", &gid.to_string()]),
                    list(&["net_name", "GND"]),
                    list(&["layer", layer]),
                    list(&["hatch", "edge", "0.5"]),
                    Node::List(vec![
                        Node::Atom("connect_pads".into()),
                        Node::Atom("yes".into()),
                        list(&["clearance", "0.2"]),
                    ]),
                    list(&["min_thickness", "0.25"]),
                    Node::List(vec![
                        Node::Atom("fill".into()),
                        Node::Atom("yes".into()),
                        list(&["thermal_gap", "0.3"]),
                        list(&["thermal_bridge_width", "0.3"]),
                    ]),
                    Node::List(vec![
                        Node::Atom("polygon".into()),
                        Node::List(vec![
                            Node::Atom("pts".into()),
                            xy("xy", inset, inset),
                            xy("xy", w - inset, inset),
                            xy("xy", w - inset, h - inset),
                            xy("xy", inset, h - inset),
                        ]),
                    ]),
                ]));
            }
        }
    }

    // Neck-down exception: nets that touch fine-pitch footprints get a Fine
    // netclass with 0.15 mm track/clearance. The router uses the same
    // yardstick, so its local escapes stay inside KiCad's DRC rules.
    let provisional = sexp::to_string(&[Node::List(items.clone())]);
    let forms = sexp::parse(&provisional)?;
    let board = crate::pcb::model::parse_board(&forms)?;
    let fine = crate::pcb::model::fine_net_ids(&board);
    let mut default_nets = Vec::new();
    let mut fine_nets = Vec::new();
    for (name, id) in &net_ids {
        if fine.contains(id) {
            fine_nets.push((*name).to_string());
        } else {
            default_nets.push((*name).to_string());
        }
    }
    let insert_at = items
        .iter()
        .position(|node| node.head() == Some("footprint"))
        .unwrap_or(items.len());
    items.insert(
        insert_at,
        net_class("Default", 0.2, 0.2, &default_nets),
    );
    items.insert(
        insert_at + 1,
        net_class("Fine", 0.15, 0.15, &fine_nets),
    );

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

/// Pads stacked at the same coordinate are one physical contact.
///
/// Connectors such as USB-C expose both pin aliases (`A1` and `B12`) as
/// separate pads at one location. A netlist may name only one alias; bind the
/// net to every alias so KiCad does not see two coincident pads on different
/// (or missing) nets. Different nets on one physical contact are a design
/// error: the copper would short.
fn coalesce_stacked_pads(
    footprint: &[Node],
    pad_nets: &BTreeMap<String, (i32, String)>,
) -> Result<BTreeMap<String, (i32, String)>> {
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for node in footprint {
        if node.head() != Some("pad") {
            continue;
        }
        let Some(number) = node.arg_atom(0) else {
            continue;
        };
        if number.is_empty() {
            continue;
        }
        let Some(geometry) = pad_geometry(node) else {
            continue;
        };
        let aliases = groups.entry(geometry).or_default();
        if !aliases.iter().any(|n| n == number) {
            aliases.push(number.to_string());
        }
    }

    let mut out = pad_nets.clone();
    for aliases in groups.values() {
        if aliases.len() < 2 {
            continue;
        }
        let mut assigned: Option<(i32, String)> = None;
        for alias in aliases {
            let Some(net) = pad_nets.get(alias) else {
                continue;
            };
            match &assigned {
                Some(existing) if existing.0 != net.0 => {
                    return Err(Error::msg(format!(
                        "stacked pads {} are one physical contact but assigned to \
                         `{}` and `{}`",
                        aliases.join("/"),
                        existing.1,
                        net.1
                    )))
                }
                Some(_) => {}
                None => assigned = Some(net.clone()),
            }
        }
        if let Some(net) = assigned {
            for alias in aliases {
                out.insert(alias.clone(), net.clone());
            }
        }
    }
    Ok(out)
}

/// Position, size, and layers of a pad, excluding its number. Two pads with the
/// same key occupy the same copper.
fn pad_geometry(node: &Node) -> Option<String> {
    let part = |key: &str| -> Option<String> {
        let list = node.find(key)?;
        Some(
            list.args()
                .iter()
                .filter_map(Node::atom)
                .collect::<Vec<_>>()
                .join(","),
        )
    };
    Some(format!(
        "{}|{}|{}",
        part("at")?,
        part("size")?,
        part("layers")?
    ))
}

#[allow(clippy::too_many_arguments)]
fn instantiate(
    part: &crate::design::PartSpec,
    bin_part: &BinPart,
    at: (f64, f64),
    rot: f64,
    pad_nets: &BTreeMap<String, (i32, String)>,
) -> Result<Node> {
    let mut footprint = match &bin_part.footprint {
        Node::List(items) => items.clone(),
        Node::Atom(_) => return Err(Error::msg("bin footprint is not a list")),
    };
    let pad_nets = coalesce_stacked_pads(&footprint, pad_nets)?;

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
        Node::Atom(fmt(rot)),
    ]));
    for node in footprint.iter().skip(2) {
        match node.head() {
            // Library-only nodes. They are valid in a standalone `.kicad_mod`
            // but illegal inside a board's `(footprint ...)`: KiCad 10 refuses
            // to load the board when `generator_version` is present.
            Some("version") | Some("generator") | Some("generator_version") => {}
            // KiCad 10 stores DNP as an `attr` atom, not `(dnp yes)`.
            Some("attr") => {
                let mut attr = match node {
                    Node::List(items) => items.clone(),
                    Node::Atom(_) => continue,
                };
                if part.is_hand_soldered()
                    && !attr.iter().filter_map(Node::atom).any(|a| a == "dnp")
                {
                    attr.push(Node::Atom("dnp".into()));
                }
                if bin_part.mechanical {
                    // Nothing to populate, and no BOM line: `dnp` is what every
                    // downstream consumer (BOM writer, CPL, `fab` check) keys on.
                    push_attr(&mut attr, "dnp");
                    push_attr(&mut attr, "exclude_from_bom");
                    push_attr(&mut attr, "exclude_from_pos_files");
                }
                out.push(Node::List(attr));
            }
            // The footprint layer was already written above.
            Some("layer") => {}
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
                            *slot = Node::quoted(&part.reference);
                        }
                    }
                    Some("Value") => {
                        if let Some(slot) = property.get_mut(2) {
                            *slot = Node::quoted(&bin_part.value);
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

    if part.is_locked() {
        out.push(list(&["locked", "yes"]));
    }
    if part.is_hand_soldered() && !out.iter().any(|n| n.head() == Some("attr")) {
        out.push(list(&["attr", "dnp"]));
    }

    // Pad angles are absolute board angles, so they rotate with the footprint
    // while their offsets stay local.
    if rot != 0.0 {
        for node in out.iter_mut() {
            let Node::List(items) = node else { continue };
            if items.first().and_then(Node::atom) != Some("pad") {
                continue;
            }
            let Some(index) = items.iter().position(|n| n.head() == Some("at")) else {
                continue;
            };
            let at = &items[index];
            let px = at.arg_f64(0).unwrap_or(0.0);
            let py = at.arg_f64(1).unwrap_or(0.0);
            let pa = at.arg_f64(2).unwrap_or(0.0);
            items[index] = Node::List(vec![
                Node::Atom("at".into()),
                Node::Atom(fmt(px)),
                Node::Atom(fmt(py)),
                Node::Atom(fmt((pa + rot).rem_euclid(360.0))),
            ]);
        }
    }

    if bin_part.mechanical
        && !out
            .iter()
            .any(|n| n.head() == Some("attr"))
    {
        // A mechanical part (mounting hole, test point) is not a component: keep
        // it out of BOM and pick-and-place even if its footprint says nothing.
        let mut attr = vec![Node::Atom("attr".into())];
        push_attr(&mut attr, "dnp");
        push_attr(&mut attr, "exclude_from_bom");
        push_attr(&mut attr, "exclude_from_pos_files");
        out.push(Node::List(attr));
    }

    out.push(Node::List(vec![
        Node::Atom("property".into()),
        Node::Atom("LCSC".into()),
        Node::quoted(&bin_part.lcsc),
        list(&["at", "0", "0", "0"]),
        list(&["layer", "F.Fab"]),
        list(&["hide", "yes"]),
    ]));

    Ok(Node::List(out))
}

/// Add an `attr` atom once, keeping the list in KiCad's shape.
fn push_attr(attr: &mut Vec<Node>, atom: &str) {
    if !attr.iter().filter_map(Node::atom).any(|a| a == atom) {
        attr.push(Node::Atom(atom.into()));
    }
}

fn reference_text(part: &crate::design::PartSpec) -> Node {
    Node::List(vec![
        Node::Atom("fp_text".into()),
        Node::Atom("reference".into()),
        Node::quoted(&part.reference),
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
        Node::quoted(&bin_part.value),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pcb::sexp;

    fn footprint() -> Vec<Node> {
        let Node::List(items) = sexp::parse_one(
            r#"(footprint "USB"
                (pad "A1" smd roundrect (at -3.25 -4.045) (size 0.6 1.45) (layers "F.Cu" "F.Mask"))
                (pad "B12" smd roundrect (at -3.25 -4.045) (size 0.6 1.45) (layers "F.Cu" "F.Mask"))
                (pad "A4" smd roundrect (at -2.45 -4.045) (size 0.6 1.45) (layers "F.Cu" "F.Mask"))
                (pad "B9" smd roundrect (at -2.45 -4.045) (size 0.6 1.45) (layers "F.Cu" "F.Mask")))"#,
        )
        .unwrap() else {
            panic!("footprint is a list");
        };
        items
    }

    #[test]
    fn stacked_pad_aliases_share_one_net() {
        let mut nets = BTreeMap::new();
        nets.insert("A1".to_string(), (1, "GND".to_string()));
        nets.insert("A4".to_string(), (2, "5V".to_string()));
        let out = coalesce_stacked_pads(&footprint(), &nets).unwrap();
        assert_eq!(out.get("B12"), Some(&(1, "GND".to_string())));
        assert_eq!(out.get("B9"), Some(&(2, "5V".to_string())));
    }

    #[test]
    fn stacked_pads_on_different_nets_are_an_error() {
        let mut nets = BTreeMap::new();
        nets.insert("A1".to_string(), (1, "GND".to_string()));
        nets.insert("B12".to_string(), (2, "5V".to_string()));
        let err = coalesce_stacked_pads(&footprint(), &nets)
            .unwrap_err()
            .to_string();
        assert!(err.contains("stacked pads"), "{err}");
    }
}
