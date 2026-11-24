use std::path::Path;

use ferrite::compile::compile;
use ferrite::design::{load_design, validate};
use ferrite::parts_bin::load_bin;
use ferrite::pcb::{model::parse_board, sexp};

fn compile_ok() -> ferrite::compile::CompiledBoard {
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    let d = load_design(Path::new("tests/fixtures/design-ok.json")).unwrap();
    validate(&d, &bin).unwrap();
    compile(&d, &bin).unwrap()
}

#[test]
fn compiles_valid_design() {
    let out = compile_ok();
    let board = parse_board(&sexp::parse(&out.board_text).unwrap()).unwrap();
    assert_eq!(board.footprints.len(), 3);
    assert_eq!(board.nets.len(), 4); // net 0 + 3 named
    assert!(board.outline.is_some());
    assert!(out.netlist_md.contains("| J1 | 1 |"));
}

#[test]
fn outline_matches_board_spec() {
    let out = compile_ok();
    let board = parse_board(&sexp::parse(&out.board_text).unwrap()).unwrap();
    let outline = board.outline.unwrap();
    assert!((outline.w - 40.0).abs() < 1e-6);
    assert!((outline.h - 30.0).abs() < 1e-6);
}

#[test]
fn pads_are_bound_to_nets() {
    let out = compile_ok();
    let board = parse_board(&sexp::parse(&out.board_text).unwrap()).unwrap();
    let j1 = board.footprints.iter().find(|f| f.reference == "J1").unwrap();
    let pad1 = j1.pad("1").unwrap();
    let rail = board.nets.iter().find(|n| n.name == "3V3").unwrap();
    assert_eq!(pad1.net_id, rail.id);

    let r2 = board.footprints.iter().find(|f| f.reference == "R2").unwrap();
    let gnd = board.nets.iter().find(|n| n.name == "GND").unwrap();
    assert_eq!(r2.pad("2").unwrap().net_id, gnd.id);
}

#[test]
fn locked_part_keeps_requested_position() {
    let out = compile_ok();
    let board = parse_board(&sexp::parse(&out.board_text).unwrap()).unwrap();
    let j1 = board.footprints.iter().find(|f| f.reference == "J1").unwrap();
    assert_eq!(j1.at, (2.0, 15.0));
}

#[test]
fn netlist_md_is_a_connectivity_table() {
    let out = compile_ok();
    assert!(out.netlist_md.contains("| Ref | Pad | Net |"));
    assert!(out.netlist_md.contains("R1"));
    assert!(out.netlist_md.contains("GND"));
}

#[test]
fn compiled_board_round_trips_through_the_parser() {
    let out = compile_ok();
    let once = sexp::to_string(&sexp::parse(&out.board_text).unwrap());
    let twice = sexp::to_string(&sexp::parse(&once).unwrap());
    assert_eq!(once, twice);
}

#[test]
fn fine_pitch_design_gets_neckdown_netclass() {
    let bin = load_bin(Path::new("parts")).unwrap();
    let d = load_design(Path::new("tests/fixtures/board-12.json")).unwrap();
    let compiled = compile(&d, &bin).unwrap();
    // The RP2040 QFN is a fine-pitch footprint, so its nets land in the Fine
    // netclass with the documented 0.15 mm neck-down rules.
    assert!(compiled.board_text.contains("(net_class Fine"), "{}", compiled.board_text);
    assert!(compiled.board_text.contains("(clearance 0.15)"));
    assert!(compiled.board_text.contains("(add_net USB_DP)"));
    assert!(compiled.board_text.contains("(net_class Default"));
}

#[test]
fn hand_soldered_parts_compile_to_dnp() {
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    let d = load_design(Path::new("tests/fixtures/design-hand-solder.json")).unwrap();
    validate(&d, &bin).unwrap();
    let text = compile(&d, &bin).unwrap().board_text;
    let board = parse_board(&sexp::parse(&text).unwrap()).unwrap();
    let r1 = board.footprints.iter().find(|f| f.reference == "R1").unwrap();
    assert!(r1.dnp, "hand-soldered R1 must carry DNP");
    let j1 = board.footprints.iter().find(|f| f.reference == "J1").unwrap();
    assert!(!j1.dnp);
}

#[test]
fn board_defines_the_fabrication_layers() {
    let out = compile_ok();
    for layer in ["F.Mask", "B.Mask", "F.Paste", "B.Paste", "F.SilkS", "B.SilkS"] {
        assert!(
            out.board_text.contains(layer),
            "board must declare {layer} so gerbers include it"
        );
    }
    assert!(
        out.board_text.contains("(aux_axis_origin 0 30)"),
        "drill/place origin must sit at the board's bottom-left"
    );
}
