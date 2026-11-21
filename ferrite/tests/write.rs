use ferrite::pcb::model::parse_board;
use ferrite::pcb::sexp;
use ferrite::pcb::write::{append_segment, append_via, set_footprint_at, strip_routing};
use ferrite::pcb::model::{Segment, Via};

fn led_forms() -> Vec<sexp::Node> {
    let text = std::fs::read_to_string("tests/fixtures/led.kicad_pcb").unwrap();
    sexp::parse(&text).unwrap()
}

#[test]
fn placement_edit_is_surgical() {
    let mut forms = led_forms();
    set_footprint_at(&mut forms, "D1", 10.0, 20.0, 90.0).unwrap();
    let out = sexp::to_string(&forms);
    assert!(out.contains("(at 10 20 90)"));

    let board = parse_board(&sexp::parse(&out).unwrap()).unwrap();
    assert_eq!(board.footprints[0].at, (10.0, 20.0));
    assert_eq!(board.footprints[0].rot, 90.0);
    // Untouched geometry survives.
    assert_eq!(board.segments.len(), 1);
    assert_eq!(board.vias.len(), 1);
    assert!(board.outline.is_some());
}

#[test]
fn placement_edit_leaves_other_footprints_alone() {
    let mut forms = led_forms();
    let before = sexp::to_string(&forms);
    set_footprint_at(&mut forms, "D1", 11.0, 21.0, 0.0).unwrap();
    let after = sexp::to_string(&forms);
    // Same number of lines: nothing structural was added or removed.
    assert_eq!(before.lines().count(), after.lines().count());
    assert!(after.contains("(gr_rect (start 10 10) (end 60 50)"));
}

#[test]
fn unknown_reference_errors() {
    let mut forms = led_forms();
    assert!(set_footprint_at(&mut forms, "U9", 0.0, 0.0, 0.0).is_err());
}

#[test]
fn appends_segment_and_via() {
    let mut forms = led_forms();
    append_segment(&mut forms, &Segment {
        start: (1.0, 2.0),
        end: (3.0, 4.0),
        width: 0.2,
        layer: "F.Cu".into(),
        net_id: 1,
    }).unwrap();
    append_via(&mut forms, &Via { at: (3.0, 4.0), size: 0.45, drill: 0.2, net_id: 1 }).unwrap();

    let board = parse_board(&sexp::parse(&sexp::to_string(&forms)).unwrap()).unwrap();
    assert_eq!(board.segments.len(), 2);
    assert_eq!(board.vias.len(), 2);
    assert_eq!(board.segments[1].width, 0.2);
}

#[test]
fn strip_routing_removes_only_copper() {
    let mut forms = led_forms();
    let removed = strip_routing(&mut forms);
    assert_eq!(removed, 2); // one segment + one via

    let board = parse_board(&sexp::parse(&sexp::to_string(&forms)).unwrap()).unwrap();
    assert_eq!(board.segments.len(), 0);
    assert_eq!(board.vias.len(), 0);
    assert_eq!(board.footprints.len(), 1);
    assert!(board.outline.is_some());
}
