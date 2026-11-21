//! Netlist -> board -> placement -> routing, on a realistic hobbyist design.

use std::path::Path;

use ferrite::compile::compile;
use ferrite::design::{load_design, validate};
use ferrite::parts_bin::load_bin;
use ferrite::pcb::model::parse_board;
use ferrite::pcb::sexp;
use ferrite::placer::{anneal, PlaceOptions};
use ferrite::router::{route, Layers, RouteOptions};

fn compiled() -> (String, String) {
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    let design = load_design(Path::new("tests/fixtures/design-ok.json")).unwrap();
    validate(&design, &bin).unwrap();
    let out = compile(&design, &bin).unwrap();
    (out.board_text, out.netlist_md)
}

#[test]
fn netlist_to_routed_board() {
    let (board_text, netlist_md) = compiled();
    assert!(netlist_md.contains("| Ref | Pad | Net |"));

    let forms = sexp::parse(&board_text).unwrap();
    let mut board = parse_board(&forms).unwrap();
    assert_eq!(board.footprints.len(), 3);

    // Placement: the locked connector stays put, nothing overlaps, nothing leaves.
    let before = board.footprints[0].at;
    let place_report = anneal(
        &mut board,
        &PlaceOptions {
            lock: vec!["J1".into()],
            seed: 42,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(place_report.overlaps, 0, "{place_report:?}");
    assert_eq!(place_report.edge_overflows, 0, "{place_report:?}");
    assert_eq!(board.footprints[0].at, before);

    // Routing: at least the two simple nets complete, or failures are reported
    // with an on-board bottleneck coordinate (never silently dropped).
    let route_report = route(
        &mut board,
        &RouteOptions {
            layers: Layers::Two,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert!(route_report.routed > 0, "{route_report:?}");
    for unrouted in &route_report.unrouted {
        let outline = board.outline.unwrap();
        assert!(outline.contains(unrouted.bottleneck), "{unrouted:?}");
    }

    // The routed board still round-trips through the writer and the parser.
    let mut forms = forms;
    for fp in &board.footprints {
        ferrite::pcb::write::set_footprint_at(&mut forms, &fp.reference, fp.at.0, fp.at.1, fp.rot)
            .unwrap();
    }
    let placed = sexp::to_string(&forms);
    let mut placed_forms = sexp::parse(&placed).unwrap();
    for seg in &board.segments {
        ferrite::pcb::write::append_segment(&mut placed_forms, seg).unwrap();
    }
    let final_text = sexp::to_string(&placed_forms);
    let reparsed = parse_board(&sexp::parse(&final_text).unwrap()).unwrap();
    assert_eq!(reparsed.footprints.len(), 3);
    assert_eq!(reparsed.segments.len(), board.segments.len());
}

#[test]
fn every_generated_pad_is_bound_to_a_declared_net() {
    let (board_text, _) = compiled();
    let board = parse_board(&sexp::parse(&board_text).unwrap()).unwrap();
    let declared: Vec<i32> = board.nets.iter().map(|n| n.id).collect();
    for fp in &board.footprints {
        for pad in &fp.pads {
            assert!(
                declared.contains(&pad.net_id),
                "{} pad {} points at undeclared net {}",
                fp.reference,
                pad.number,
                pad.net_id
            );
        }
    }
}
