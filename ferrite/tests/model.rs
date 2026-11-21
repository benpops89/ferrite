use std::path::Path;

use ferrite::pcb::model::parse_board;
use ferrite::pcb::sexp;

fn led() -> ferrite::pcb::model::Board {
    let text = std::fs::read_to_string("tests/fixtures/led.kicad_pcb").unwrap();
    parse_board(&sexp::parse(&text).unwrap()).unwrap()
}

#[test]
fn parses_led_fixture() {
    let board = led();
    assert_eq!(board.footprints.len(), 1);
    assert_eq!(board.footprints[0].reference, "D1");
    assert_eq!(board.segments.len(), 1);
    assert_eq!(board.vias.len(), 1);
    assert!(board.outline.is_some());
}

#[test]
fn reads_position_rotation_and_pads() {
    let board = led();
    let fp = &board.footprints[0];
    assert_eq!(fp.at, (50.0, 40.0));
    assert_eq!(fp.rot, 90.0);
    assert_eq!(fp.pads.len(), 2);
    assert_eq!(fp.pads[0].number, "1");
    assert_eq!(fp.pads[0].net_id, 2);
    // Pad offsets rotate with the footprint: 90 deg CCW (visual) sends the
    // (-0.8, 0) offset to (0, +0.8) in KiCad's y-down board coordinates.
    assert!((fp.pads[0].pos.0 - 50.0).abs() < 1e-9);
    assert!((fp.pads[0].pos.1 - 40.8).abs() < 1e-9);
}

#[test]
fn reads_net_table_and_outline() {
    let board = led();
    assert_eq!(board.nets.len(), 3); // includes net 0 ""
    assert_eq!(board.nets[2].name, "LED_A");
    let outline = board.outline.unwrap();
    assert_eq!((outline.w, outline.h), (50.0, 40.0));
}

#[test]
fn missing_reference_is_an_error_not_a_panic() {
    let text = r#"(kicad_pcb (footprint (at 0 0) (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu"))))"#;
    assert!(parse_board(&sexp::parse(text).unwrap()).is_err());
}
