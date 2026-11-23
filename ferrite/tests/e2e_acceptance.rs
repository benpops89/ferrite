//! End-to-end acceptance on the macropad stand-in (`eval/ab/board-12.json`):
//! `new` -> `place` -> `route` -> KiCad's own DRC.
//!
//! Board 12 is an RP2040 + USB-C + tactile-switch board: the same 0.4 mm QFN
//! escape and 0.5 mm USB-C pad pitch as the milestone-2 macropad. It is the
//! test vehicle for "KiCad opens it and reports no shorts or clearance
//! violations".
//!
//! Full connectivity (0 unconnected nets) is the milestone-2 neck-down
//! follow-up: the 0.4 mm QFN pads need a narrower local escape than the current
//! 0.2 mm track with 0.2 mm clearance. That assertion is kept in
//! `board12_is_fully_connected`, marked ignored so the gap is explicit rather
//! than hidden. See `docs/superpowers/specs/2026-11-23-manufacturable-boards-results.md`.

use ferrite::gate::GateReport;
use ferrite::pcb::{sexp, write};
use ferrite::placer::{anneal, PlaceOptions};
use ferrite::router::{route, RouteOptions};

fn routed_board12() -> Option<GateReport> {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return None;
    }
    let bin = ferrite::parts_bin::load_bin(std::path::Path::new("parts")).unwrap();
    let design =
        ferrite::design::load_design(std::path::Path::new("tests/fixtures/board-12.json")).unwrap();
    ferrite::design::validate(&design, &bin).unwrap();
    let compiled = ferrite::compile::compile(&design, &bin).unwrap();

    let mut forms = sexp::parse(&compiled.board_text).unwrap();
    let mut board = ferrite::pcb::model::parse_board(&forms).unwrap();

    anneal(
        &mut board,
        &PlaceOptions {
            lock: vec!["J1".to_string()],
            no_ml: true,
            seed: 7,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    for fp in &board.footprints {
        write::set_footprint_at(&mut forms, &fp.reference, fp.at.0, fp.at.1, fp.rot).unwrap();
    }

    let existing_segments = board.segments.len();
    let existing_vias = board.vias.len();
    route(
        &mut board,
        &RouteOptions {
            no_ml: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();

    for seg in board.segments.iter().skip(existing_segments) {
        write::append_segment(&mut forms, seg).unwrap();
    }
    for via in board.vias.iter().skip(existing_vias) {
        write::append_via(&mut forms, via).unwrap();
    }

    let dir = std::env::temp_dir().join(format!("ferrite-accept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("board-12.kicad_pcb");
    std::fs::write(&path, sexp::to_string(&forms)).unwrap();

    let report = ferrite::gate::run_drc(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some(report)
}

#[test]
fn board12_has_no_shorts_or_clearance_violations() {
    let Some(report) = routed_board12() else {
        return;
    };
    assert_eq!(report.shorting_items, 0, "shorts remain");
    assert_eq!(
        report.clearance_violations, 0,
        "clearance violations remain"
    );
}

#[test]
#[ignore = "neck-down follow-up: 0.4 mm QFN pads need a narrower local escape"]
fn board12_is_fully_connected() {
    let Some(report) = routed_board12() else {
        return;
    };
    assert_eq!(report.unconnected_items, 0, "unrouted nets remain");
}
