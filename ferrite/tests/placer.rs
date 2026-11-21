use ferrite::ml::NoopModel;
use ferrite::pcb::model::parse_board;
use ferrite::pcb::sexp;
use ferrite::placer::{anneal, PlaceOptions};

fn board() -> ferrite::pcb::model::Board {
    let text = std::fs::read_to_string("tests/fixtures/two-overlapping.kicad_pcb").unwrap();
    parse_board(&sexp::parse(&text).unwrap()).unwrap()
}

fn opts(lock: &[&str]) -> PlaceOptions {
    PlaceOptions {
        lock: lock.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn overlapping_start_is_detected() {
    let b = board();
    let report = ferrite::placer::evaluate(&b);
    assert!(report.overlaps > 0, "fixture should start overlapping");
}

#[test]
fn removes_overlap_and_keeps_locked_parts_still() {
    let mut b = board();
    let locked_before = b.footprints[0].at;
    let report = anneal(&mut b, &opts(&["J1"]), None).unwrap();

    assert_eq!(report.overlaps, 0, "place left overlaps: {report:?}");
    assert_eq!(report.edge_overflows, 0, "place left edge overflow: {report:?}");

    let j1 = b.footprints.iter().find(|f| f.reference == "J1").unwrap();
    assert_eq!(j1.at, locked_before);
}

#[test]
fn placement_is_deterministic_for_a_seed() {
    let mut a = board();
    let mut b = board();
    let mut o = opts(&["J1"]);
    o.seed = 7;
    anneal(&mut a, &o, None).unwrap();
    anneal(&mut b, &o, None).unwrap();
    for (fa, fb) in a.footprints.iter().zip(b.footprints.iter()) {
        assert_eq!(fa.reference, fb.reference);
        assert_eq!(fa.at, fb.at);
        assert_eq!(fa.rot, fb.rot);
    }
}

#[test]
fn warm_start_barely_moves_things() {
    let mut cold = board();
    let mut warm = board();
    let cold_report = anneal(&mut cold, &opts(&["J1"]), None).unwrap();
    let mut warm_opts = opts(&["J1"]);
    warm_opts.warm_start = true;
    let warm_report = anneal(&mut warm, &warm_opts, None).unwrap();

    assert!(warm_report.max_displacement_mm <= 5.0, "{warm_report:?}");
    assert!(cold_report.max_displacement_mm >= warm_report.max_displacement_mm);
}

#[test]
fn accepts_a_density_model() {
    let mut b = board();
    let report = anneal(&mut b, &opts(&["J1"]), Some(&NoopModel)).unwrap();
    assert_eq!(report.overlaps, 0);
    assert!(report.hotspot >= 0.0);
}

#[test]
fn parts_stay_inside_the_board() {
    let mut b = board();
    anneal(&mut b, &opts(&["J1"]), None).unwrap();
    let outline = b.outline.unwrap();
    for fp in &b.footprints {
        assert!(outline.contains(fp.at), "{} escaped to {:?}", fp.reference, fp.at);
    }
}
