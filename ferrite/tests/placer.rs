use ferrite::ml::NoopModel;
use ferrite::pcb::model::{parse_board, Pad};
use ferrite::pcb::sexp;
use ferrite::placer::{anneal, PlaceOptions};

fn pad_with_size(number: &str, net_id: i32, pos: (f64, f64), size: (f64, f64), layers: &[&str]) -> Pad {
    Pad {
        number: number.into(),
        net_id,
        pos,
        offset: (0.0, 0.0),
        size,
        layers: layers.iter().map(|l| (*l).to_string()).collect(),
        drilled: false,
    }
}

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

fn fine_pitch_board(locked: bool) -> ferrite::pcb::model::Board {
    use ferrite::pcb::model::{Board, Footprint, Rect};
    let pads = [10.0, 10.4, 10.8, 11.2]
        .into_iter()
        .enumerate()
        .map(|(i, x)| {
            let mut pad = pad_with_size(&format!("{}", i + 1), 1, (x, 10.0), (0.2, 0.5), &["F.Cu"]);
            pad.offset = (x - 10.0, 0.0);
            pad
        })
        .collect();
    Board {
        layers: 2,
        outline: Some(Rect { x: 0.0, y: 0.0, w: 40.0, h: 30.0 }),
        footprints: vec![
            Footprint {
                reference: "U1".into(), at: (10.0, 10.0), rot: 0.0, pads,
                courtyard: None, dnp: false, locked: false,
            },
            Footprint {
                reference: "R1".into(), at: (12.5, 10.0), rot: 0.0, pads: vec![],
                courtyard: Some(Rect { x: -1.0, y: -1.0, w: 2.0, h: 2.0 }), dnp: false,
                locked,
            },
        ],
        ..Board::default()
    }
}

#[test]
fn escape_repair_moves_an_unlocked_blocker() {
    let mut board = fine_pitch_board(false);
    let moved = ferrite::placer::repair_escapes(&mut board);
    assert!(moved >= 1, "blocker should have moved");
    assert!(
        board.footprints[1].at.0 > 12.6,
        "R1 at {:?} still covers the fine-pitch lanes",
        board.footprints[1].at
    );
}

#[test]
fn escape_repair_leaves_a_locked_blocker_alone() {
    let mut board = fine_pitch_board(true);
    let before = board.footprints[1].at;
    let moved = ferrite::placer::repair_escapes(&mut board);
    assert_eq!(moved, 0);
    assert_eq!(board.footprints[1].at, before);
}
