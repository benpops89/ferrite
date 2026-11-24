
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

#[test]
fn kicad5_module_footprints_are_parsed() {
    let text = include_str!("fixtures/v5-module.kicad_pcb");
    let board = parse_board(&sexp::parse(text).unwrap()).unwrap();

    assert_eq!(board.footprints.len(), 1);
    let fp = &board.footprints[0];
    assert_eq!(fp.reference, "U1");
    assert_eq!(fp.at, (50.0, 40.0));
    assert_eq!(fp.pads.len(), 2);
    assert_eq!(fp.pads[0].number, "1");
    assert_eq!(fp.pads[0].net_id, 2);
    assert_eq!(fp.pads[0].size, (1.0, 0.9));
}

#[test]
fn module_and_footprint_nodes_are_each_counted_once() {
    let text = r#"(kicad_pcb (version 20240108) (generator "pcbnew")
      (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
      (net 0 "")
      (module "Old:FP" (layer "F.Cu") (at 10 10)
        (fp_text reference "U1" (at 0 0) (layer "F.SilkS"))
        (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 0)))
      (footprint "New:FP" (layer "F.Cu") (at 20 20)
        (fp_text reference "U2" (at 0 0) (layer "F.SilkS"))
        (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net 0)))
      (gr_rect (start 0 0) (end 40 40) (layer "Edge.Cuts")))"#;
    let board = parse_board(&sexp::parse(text).unwrap()).unwrap();

    assert_eq!(board.footprints.len(), 2);
    let refs: Vec<&str> = board.footprints.iter().map(|f| f.reference.as_str()).collect();
    assert_eq!(refs, vec!["U1", "U2"]);
}

#[test]
fn parses_keepout_zones() {
    let text = r#"(kicad_pcb (version 20240108) (generator "pcbnew")
      (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
      (setup (pad_to_mask_clearance 0))
      (net 0 "") (net 1 "GND")
      (gr_rect (start 0 0) (end 20 20) (stroke (width 0.1) (type default)) (fill none) (layer "Edge.Cuts"))
      (zone (net 1) (net_name "GND") (layer "F.Cu")
        (keepout (tracks not_allowed) (vias not_allowed))
        (polygon (pts (xy 1 1) (xy 5 1) (xy 5 5) (xy 1 5)))))"#;
    let board = parse_board(&sexp::parse(text).unwrap()).unwrap();
    assert_eq!(board.keepouts.len(), 1);
    assert_eq!(board.keepouts[0].layer, "F.Cu");
    assert!(board.keepouts[0].tracks && board.keepouts[0].vias);
    assert_eq!(board.keepouts[0].points.len(), 4);
}
