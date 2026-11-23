//! End-to-end acceptance on the macropad stand-in (`eval/ab/board-12.json`):
//! `new` -> `place` -> `route` -> KiCad's own DRC.
//!
//! Board 12 is an RP2040 + USB-C + tactile-switch board: the same 0.4 mm QFN
//! escape and 0.5 mm USB-C pad pitch as the milestone-2 macropad. It is the
//! test vehicle for "KiCad opens it and reports no shorts or clearance
//! violations".
//!
//! Full connectivity is enforced too: the 0.4 mm QFN nets route under the
//! documented Fine netclass (0.15 mm track/clearance) that `compile` emits.
//! See `docs/superpowers/specs/2026-11-23-manufacturable-boards-results.md`.

use ferrite::gate::GateReport;
use ferrite::pcb::{sexp, write};
use ferrite::placer::{anneal, PlaceOptions};
use ferrite::router::{route, RouteOptions};

fn routed_board(design_path: &str, tag: &str) -> Option<GateReport> {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return None;
    }
    let bin = ferrite::parts_bin::load_bin(std::path::Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(std::path::Path::new(design_path)).unwrap();
    ferrite::design::validate(&design, &bin).unwrap();
    let compiled = ferrite::compile::compile(&design, &bin).unwrap();
    // Design-locked parts keep the layout the fixture author chose.
    let lock: Vec<String> = design
        .parts
        .iter()
        .filter(|p| p.is_locked())
        .map(|p| p.reference.clone())
        .collect();

    let mut forms = sexp::parse(&compiled.board_text).unwrap();
    let mut board = ferrite::pcb::model::parse_board(&forms).unwrap();

    anneal(
        &mut board,
        &PlaceOptions {
            lock,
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

    let dir = std::env::temp_dir().join(format!("ferrite-accept-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("board-{tag}.kicad_pcb"));
    std::fs::write(&path, sexp::to_string(&forms)).unwrap();

    let report = ferrite::gate::run_drc(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some(report)
}

#[test]
fn board12_has_no_shorts_or_clearance_violations() {
    let Some(report) = routed_board("tests/fixtures/board-12.json", "12-shorts") else {
        return;
    };
    assert_eq!(report.shorting_items, 0, "shorts remain");
    assert_eq!(
        report.clearance_violations, 0,
        "clearance violations remain"
    );
}

#[test]
fn board12_is_fully_connected() {
    let Some(report) = routed_board("tests/fixtures/board-12.json", "12-connected") else {
        return;
    };
    assert_eq!(report.unconnected_items, 0, "unrouted nets remain");
}

/// Board 6 is the second A/B acceptance board: RP2040 + USB-C + support parts.
/// Its layout is design-locked, so it pins routing and the KiCad gate on a
/// 0.4 mm-pitch QFN escape field without depending on placement luck.
#[test]
fn board6_has_no_shorts_clearance_or_unconnected() {
    let Some(report) = routed_board("../eval/ab/board-6.json", "6") else {
        return;
    };
    assert_eq!(report.shorting_items, 0, "shorts remain");
    assert_eq!(
        report.clearance_violations, 0,
        "clearance violations remain"
    );
    assert_eq!(report.unconnected_items, 0, "unrouted nets remain");
}
