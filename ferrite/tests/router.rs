use ferrite::pcb::model::{Board, Footprint, Net, Pad, Rect, Segment};
use ferrite::pcb::sexp;
use ferrite::router::{route, FailureKind, Layers, RouteOptions};

fn pad(number: &str, net_id: i32, pos: (f64, f64)) -> Pad {
    Pad {
        number: number.into(),
        net_id,
        pos,
        offset: (0.0, 0.0),
        size: (1.0, 1.0),
        layers: vec!["F.Cu".into()],
        drilled: false,
    }
}

fn pad_with_layers(number: &str, net_id: i32, layers: &[&str]) -> Pad {
    let mut p = pad(number, net_id, (0.0, 0.0));
    p.layers = layers.iter().map(|l| (*l).to_string()).collect();
    p
}

fn pad_with_size(
    number: &str,
    net_id: i32,
    pos: (f64, f64),
    size: (f64, f64),
    layers: &[&str],
) -> Pad {
    let mut p = pad(number, net_id, pos);
    p.size = size;
    p.layers = layers.iter().map(|l| (*l).to_string()).collect();
    p
}

fn two_pin_board() -> Board {
    Board {
        layers: 2,
        outline: Some(Rect { x: 0.0, y: 0.0, w: 40.0, h: 30.0 }),
        nets: vec![
            Net { id: 0, name: "".into() },
            Net { id: 1, name: "SIG".into() },
        ],
        footprints: vec![
            Footprint {
                reference: "J1".into(),
                at: (8.0, 10.0),
                rot: 0.0,
                pads: vec![pad("1", 1, (8.0, 10.0))],
                courtyard: Some(Rect { x: -1.0, y: -1.0, w: 2.0, h: 2.0 }),
                dnp: false,
                locked: false,
            },
            Footprint {
                reference: "J2".into(),
                at: (32.0, 20.0),
                rot: 0.0,
                pads: vec![pad("1", 1, (32.0, 20.0))],
                courtyard: Some(Rect { x: -1.0, y: -1.0, w: 2.0, h: 2.0 }),
                dnp: false,
                locked: false,
            },
        ],
        segments: vec![],
        vias: vec![],
        keepouts: vec![],
    }
}

fn small_board() -> Board {
    let mut b = two_pin_board();
    b.outline = Some(Rect { x: 0.0, y: 0.0, w: 16.0, h: 12.0 });
    b.footprints[0].at = (4.0, 6.0);
    b.footprints[0].pads[0].pos = (4.0, 6.0);
    b.footprints[1].at = (12.0, 6.0);
    b.footprints[1].pads[0].pos = (12.0, 6.0);
    b
}

fn opts() -> RouteOptions {
    RouteOptions::default()
}

/// Four 0.2 mm segments forming a 1.6 mm square around `pos`, on each layer.
fn ring_around(pos: (f64, f64), net_id: i32, layers: &[&str]) -> Vec<Segment> {
    let (x, y) = pos;
    let h = 0.8;
    let mut out = Vec::new();
    for layer in layers {
        for (a, b) in [
            ((x - h, y - h), (x + h, y - h)),
            ((x + h, y - h), (x + h, y + h)),
            ((x + h, y + h), (x - h, y + h)),
            ((x - h, y + h), (x - h, y - h)),
        ] {
            out.push(Segment { start: a, end: b, width: 0.2, layer: (*layer).into(), net_id });
        }
    }
    out
}

#[test]
fn blocked_goal_reports_goal_blocked() {
    let mut b = small_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    b.segments.extend(ring_around((12.0, 6.0), 2, &["F.Cu", "B.Cu"]));
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 0);
    assert_eq!(report.unrouted[0].failure, FailureKind::GoalBlocked);
    let a = report.attempts.iter().find(|a| a.net == "SIG").unwrap();
    assert_eq!(a.failure, Some(FailureKind::GoalBlocked));
    assert!(a.expanded > 0);
}

#[test]
fn blocked_start_reports_start_blocked() {
    let mut b = small_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    b.segments.extend(ring_around((4.0, 6.0), 2, &["F.Cu", "B.Cu"]));
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 0);
    assert_eq!(report.unrouted[0].failure, FailureKind::StartBlocked);
}

#[test]
fn unreachable_but_open_goal_reports_exhausted() {
    let mut b = small_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    for layer in ["F.Cu", "B.Cu"] {
        for i in 0..60 {
            let y = 0.3 + i as f64 * 0.2;
            b.segments.push(Segment { start: (8.0, y), end: (8.0, y + 0.2), width: 0.3, layer: layer.into(), net_id: 2 });
        }
    }
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 0);
    assert_eq!(report.unrouted[0].failure, FailureKind::Exhausted);
}

#[test]
fn pad_layers_map_to_routed_layers() {
    use ferrite::router::pad_layer_indices;
    let layers = ["F.Cu", "B.Cu"];
    assert_eq!(pad_layer_indices(&pad_with_layers("1", 1, &["F.Cu"]), &layers), vec![0]);
    assert_eq!(pad_layer_indices(&pad_with_layers("1", 1, &["*.Cu"]), &layers), vec![0, 1]);
    assert_eq!(pad_layer_indices(&pad_with_layers("1", 1, &["F.Mask"]), &layers), vec![0, 1]);
    assert_eq!(pad_layer_indices(&pad_with_layers("1", 1, &[]), &layers), vec![0, 1]);
}

#[test]
fn pad_rect_swaps_at_ninety_degrees() {
    use ferrite::router::pad_rect;
    let p = pad_with_size("1", 1, (10.0, 10.0), (6.0, 0.5), &["F.Cu"]);
    let r = pad_rect(&p, 90.0);
    assert!((r.w - 0.5).abs() < 1e-9 && (r.h - 6.0).abs() < 1e-9);
    assert!((r.x - 9.75).abs() < 1e-9 && (r.y - 7.0).abs() < 1e-9);
}

#[test]
fn smd_pad_blocks_only_its_own_layer() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    b.footprints.push(Footprint {
        reference: "U1".into(),
        at: (20.0, 15.0),
        rot: 0.0,
        pads: vec![pad_with_size("1", 2, (20.0, 15.0), (20.0, 12.0), &["F.Cu"])],
        courtyard: None,
        dnp: false,
        locked: false,
    });
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 1, "{report:?}");
    assert!(
        b.segments.iter().any(|s| s.layer == "B.Cu"),
        "must use B.Cu under the SMD pad"
    );
}

#[test]
fn through_hole_pad_blocks_every_layer() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    b.footprints.push(Footprint {
        reference: "J9".into(),
        at: (20.0, 15.0),
        rot: 0.0,
        pads: vec![pad_with_size("1", 2, (20.0, 15.0), (40.0, 12.0), &["*.Cu"])],
        courtyard: None,
        dnp: false,
        locked: false,
    });
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 0, "{report:?}");
}

#[test]
fn ground_is_fanned_out_on_four_layers() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "GND".into() });
    b.footprints[0].pads.push(pad("2", 2, (8.0, 12.0)));
    b.footprints[1].pads.push(pad("2", 2, (32.0, 22.0)));
    let mut o = opts();
    o.layers = Layers::Four;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.plane_vias, 2, "{report:?}");
    assert_eq!(report.routed, 1);
}

fn sampled_cells(segs: impl Iterator<Item = Segment>) -> std::collections::HashSet<(i64, i64, String)> {
    let mut set = std::collections::HashSet::new();
    for s in segs {
        let steps = (((s.end.0 - s.start.0).abs()).max((s.end.1 - s.start.1).abs()) / 0.02).ceil() as i32;
        for i in 0..=steps.max(1) {
            let t = i as f64 / steps.max(1) as f64;
            let x = s.start.0 + (s.end.0 - s.start.0) * t;
            let y = s.start.1 + (s.end.1 - s.start.1) * t;
            set.insert(((x * 100.0).round() as i64, (y * 100.0).round() as i64, s.layer.clone()));
        }
    }
    set
}

#[test]
fn crossing_nets_do_not_short() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "XNET".into() });
    b.footprints.push(Footprint {
        reference: "J3".into(), at: (20.0, 4.0), rot: 0.0,
        pads: vec![pad("1", 2, (20.0, 4.0))], courtyard: None, dnp: false, locked: false,
    });
    b.footprints.push(Footprint {
        reference: "J4".into(), at: (20.0, 26.0), rot: 0.0,
        pads: vec![pad("1", 2, (20.0, 26.0))], courtyard: None, dnp: false, locked: false,
    });
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 2, "{report:?}");
    let sig = sampled_cells(b.segments.iter().filter(|s| s.net_id == 1).cloned());
    let xnet = sampled_cells(b.segments.iter().filter(|s| s.net_id == 2).cloned());
    // Sampling can land either side of the crossing, so allow 0.05 mm slack.
    let mut shared = Vec::new();
    'outer: for (x, y, layer) in &sig {
        for dx in -5..=5 {
            for dy in -5..=5 {
                if xnet.contains(&(x + dx, y + dy, layer.clone())) {
                    shared.push((*x, *y));
                    break 'outer;
                }
            }
        }
    }
    assert!(shared.is_empty(), "nets share copper near {:?}", shared);
}

#[test]
fn pad_inside_edge_clearance_still_routes() {
    let mut b = two_pin_board();
    b.footprints[0].at = (0.2, 10.0);
    b.footprints[0].pads[0].pos = (0.2, 10.0);
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 1, "{report:?}");
    assert!(!b.segments.is_empty());
}

#[test]
fn search_cap_bounds_pathological_searches() {
    let mut b = small_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    for layer in ["F.Cu", "B.Cu"] {
        for i in 0..60 {
            let y = 0.3 + i as f64 * 0.2;
            b.segments.push(Segment { start: (8.0, y), end: (8.0, y + 0.2), width: 0.3, layer: layer.into(), net_id: 2 });
        }
    }
    let mut o = opts();
    o.search_cap = 100;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.unrouted.len(), 1);
    assert_eq!(report.unrouted[0].failure, FailureKind::SearchCap);
}

/// One routable net and one net whose only route is walled off.
fn mixed_board() -> Board {
    let mut b = small_board();
    b.nets.push(Net { id: 2, name: "XNET".into() });
    b.nets.push(Net { id: 9, name: "WALL".into() });
    b.footprints.push(Footprint { reference: "X1".into(), at: (4.0, 2.0), rot: 0.0, pads: vec![pad("1", 2, (4.0, 2.0))], courtyard: None, dnp: false, locked: false });
    b.footprints.push(Footprint { reference: "X2".into(), at: (12.0, 2.0), rot: 0.0, pads: vec![pad("1", 2, (12.0, 2.0))], courtyard: None, dnp: false, locked: false });
    for layer in ["F.Cu", "B.Cu"] {
        b.segments.push(Segment { start: (8.0, 0.3), end: (8.0, 4.2), width: 0.3, layer: layer.into(), net_id: 9 });
        b.segments.push(Segment { start: (8.0, 4.2), end: (13.0, 4.2), width: 0.3, layer: layer.into(), net_id: 9 });
        b.segments.push(Segment { start: (13.0, 4.2), end: (13.0, 0.3), width: 0.3, layer: layer.into(), net_id: 9 });
    }
    b
}

#[test]
fn retry_runs_and_restores_when_it_cannot_improve() {
    let mut b = mixed_board();
    let report = route(&mut b, &opts(), None).unwrap();
    assert!(report.passes >= 2, "{report:?}");
    assert_eq!(report.unrouted.len(), 1, "{report:?}");
    assert_eq!(report.unrouted[0].net, "XNET");
}

#[test]
fn zero_retry_budget_keeps_first_pass_result() {
    let mut b = mixed_board();
    let mut o = opts();
    o.retry_budget_ms = 0;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.passes, 1);
    assert_eq!(report.rips, 0);
    assert_eq!(report.unrouted.len(), 1);
    assert!(!report.timed_out);
}

#[test]
fn timeout_returns_best_known_copper() {
    let mut b = mixed_board();
    let mut o = opts();
    o.timeout_ms = 0;
    let report = route(&mut b, &o, None).unwrap();
    assert!(report.timed_out);
    assert_eq!(report.unrouted.len(), 1);
    assert!(!b.segments.is_empty(), "copper routed before the deadline is kept");
}

#[test]
fn retry_is_deterministic_and_never_rips_pre_existing_copper() {
    let mut a = mixed_board();
    let mut o = opts();
    o.incremental = true;
    let pre: Vec<Segment> = a.segments.clone();
    let before = pre.len();
    let r1 = route(&mut a, &o, None).unwrap();
    let mut c = mixed_board();
    let r2 = route(&mut c, &o, None).unwrap();
    assert_eq!(a.segments[..before], pre[..], "pre-existing copper must be unchanged");
    assert_eq!(r1.passes, r2.passes);
    assert_eq!(r1.rips, r2.rips);
    assert_eq!(a.segments, c.segments);
    assert!(a.segments[before..].iter().all(|s| s.net_id != 9), "no foreign copper added");
}

#[test]
fn plane_vias_count_only_new_fanout() {
    use ferrite::pcb::model::Via;
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "GND".into() });
    b.footprints[0].pads.push(pad("2", 2, (8.0, 12.0)));
    b.footprints[1].pads.push(pad("2", 2, (32.0, 22.0)));
    b.vias.push(Via { at: (20.0, 15.0), size: 0.4, drill: 0.2, net_id: 2 });
    let mut o = opts();
    o.layers = Layers::Four;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.plane_vias, 2, "only the two fanout vias are new: {report:?}");
}

#[test]
fn routes_a_two_pin_net() {
    let mut b = two_pin_board();
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 1, "report: {report:?}");
    assert!(report.unrouted.is_empty());
    assert!(!b.segments.is_empty());
    assert!(report.wirelength_mm > 20.0);
}

#[test]
fn traces_are_octilinear() {
    let mut b = two_pin_board();
    route(&mut b, &opts(), None).unwrap();
    for seg in &b.segments {
        let dx = (seg.end.0 - seg.start.0).abs();
        let dy = (seg.end.1 - seg.start.1).abs();
        let ok = dx < 1e-6 || dy < 1e-6 || (dx - dy).abs() < 1e-6;
        assert!(ok, "non-octilinear segment {seg:?}");
    }
}

#[test]
fn avoids_a_wall_of_foreign_copper() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    for i in 0..60 {
        let y = 5.0 + i as f64 * 0.5;
        b.segments.push(Segment {
            start: (20.0, y),
            end: (20.0, y + 0.5),
            width: 0.3,
            layer: "F.Cu".into(),
            net_id: 2,
        });
    }
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 1, "should route around the wall: {report:?}");
}

#[test]
fn reports_a_bottleneck_when_fully_blocked() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "OTHER".into() });
    for layer in ["F.Cu", "B.Cu"] {
        for i in 0..40 {
            let t = 26.0 + i as f64 * 0.2;
            b.segments.push(Segment { start: (27.0, t), end: (37.0, t), width: 0.3, layer: layer.into(), net_id: 2 });
            b.segments.push(Segment { start: (t, 15.0), end: (t, 25.0), width: 0.3, layer: layer.into(), net_id: 2 });
        }
    }
    let mut o = opts();
    o.search_cap = 5_000_000;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.routed, 0, "should not route: {report:?}");
    assert_eq!(report.unrouted.len(), 1);
    assert_eq!(report.unrouted[0].net, "SIG");
    let (x, y) = report.unrouted[0].bottleneck;
    assert!((20.0..=40.0).contains(&x) && (5.0..=30.0).contains(&y), "bottleneck {x},{y} off-board");
    let a = report.attempts.iter().find(|a| a.net == "SIG").unwrap();
    assert_eq!(a.failure, Some(FailureKind::Exhausted));
    assert!(a.closest_h > 0.0);
}

#[test]
fn routes_multipin_nets_with_steiner_taps() {
    let mut b = two_pin_board();
    b.footprints.push(Footprint {
        reference: "J3".into(),
        at: (20.0, 25.0),
        rot: 0.0,
        pads: vec![pad("1", 1, (20.0, 25.0))],
        courtyard: Some(Rect { x: -1.0, y: -1.0, w: 2.0, h: 2.0 }),
        dnp: false,
        locked: false,
    });
    let report = route(&mut b, &opts(), None).unwrap();
    assert_eq!(report.routed, 1, "3-pin net is one net: {report:?}");
    let total: f64 = b.segments.iter().map(|s| {
        ((s.end.0 - s.start.0).powi(2) + (s.end.1 - s.start.1).powi(2)).sqrt()
    }).sum();
    assert!(total > 25.0);
}

#[test]
fn gnd_and_power_are_fanned_out_on_four_layers() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "GND".into() });
    b.footprints[0].pads.push(pad("2", 2, (8.0, 12.0)));
    b.footprints[1].pads.push(pad("2", 2, (32.0, 22.0)));

    let mut o = opts();
    o.layers = Layers::Four;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.plane_vias, 2, "one via per GND pad: {report:?}");
    assert_eq!(report.routed, 1);
}

#[test]
fn incremental_leaves_existing_copper_alone() {
    let mut b = two_pin_board();
    route(&mut b, &opts(), None).unwrap();
    let before = b.segments.len();
    let mut o = opts();
    o.incremental = true;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(b.segments.len(), before);
    assert_eq!(report.routed, 0);
}

#[test]
fn single_net_filter_routes_only_that_net() {
    let mut b = two_pin_board();
    let mut o = opts();
    o.only_net = Some("NOPE".into());
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(report.routed, 0);
    assert!(b.segments.is_empty());
}

#[test]
fn routed_output_reparses() {
    let mut b = two_pin_board();
    route(&mut b, &opts(), None).unwrap();
    let mut forms = sexp::parse("(kicad_pcb (version 20240108) (generator ferrite))").unwrap();
    for seg in &b.segments {
        ferrite::pcb::write::append_segment(&mut forms, seg).unwrap();
    }
    let text = sexp::to_string(&forms);
    let reparsed = ferrite::pcb::model::parse_board(&sexp::parse(&text).unwrap()).unwrap();
    assert_eq!(reparsed.segments.len(), b.segments.len());
}

#[test]
#[allow(clippy::assertions_on_constants)]
fn via_geometry_meets_kicad_minimums() {
    assert!(
        ferrite::router::VIA_MM >= 0.5,
        "VIA_MM {}",
        ferrite::router::VIA_MM
    );
    assert!(
        ferrite::router::VIA_DRILL_MM >= 0.3,
        "VIA_DRILL_MM {}",
        ferrite::router::VIA_DRILL_MM
    );
    assert!(
        ferrite::router::PLANE_VIA_MM >= 0.5,
        "PLANE_VIA_MM {}",
        ferrite::router::PLANE_VIA_MM
    );
    assert!(
        ferrite::router::PLANE_VIA_DRILL_MM >= 0.3,
        "PLANE_VIA_DRILL_MM {}",
        ferrite::router::PLANE_VIA_DRILL_MM
    );
}

#[test]
fn copper_stays_clear_of_the_board_edge() {
    // Pads right at the edge must not produce copper that runs along Edge.Cuts.
    let mut b = two_pin_board();
    b.footprints[0].pads[0].pos = (0.5, 15.0);
    b.footprints[1].pads[0].pos = (39.5, 15.0);
    route(&mut b, &opts(), None).unwrap();

    let edge_margin = 0.2;
    for seg in &b.segments {
        for (x, y) in [seg.start, seg.end] {
            assert!(x >= edge_margin - 0.1, "copper at x={x} on the edge");
            assert!(x <= 40.0 - edge_margin + 0.1, "copper at x={x} on the edge");
            assert!(y >= edge_margin - 0.1, "copper at y={y} on the edge");
            assert!(y <= 30.0 - edge_margin + 0.1, "copper at y={y} on the edge");
        }
    }
}

#[test]
fn plane_vias_keep_hole_clearance_between_themselves() {
    let mut b = two_pin_board();
    b.nets.push(Net { id: 2, name: "GND".into() });
    b.footprints.push(Footprint {
        reference: "C1".into(), at: (10.0, 10.0), rot: 0.0,
        pads: vec![pad_with_size("1", 2, (10.0, 10.0), (0.2, 0.2), &["F.Cu"])],
        courtyard: None, dnp: false, locked: false,
    });
    b.footprints.push(Footprint {
        reference: "C2".into(), at: (10.5, 10.0), rot: 0.0,
        pads: vec![pad_with_size("1", 2, (10.5, 10.0), (0.2, 0.2), &["F.Cu"])],
        courtyard: None, dnp: false, locked: false,
    });
    let mut o = opts();
    o.layers = Layers::Four;
    let report = route(&mut b, &o, None).unwrap();
    assert_eq!(
        report.plane_vias, 1,
        "two ground pads 0.5 mm apart cannot both host a via: {report:?}"
    );
}

#[test]
fn keepout_zones_block_tracks_on_every_layer() {
    use ferrite::pcb::model::Keepout;
    let mut b = two_pin_board();
    b.outline = Some(Rect { x: 0.0, y: 0.0, w: 20.0, h: 20.0 });
    b.footprints[0].at = (2.0, 10.0);
    b.footprints[0].pads[0].pos = (2.0, 10.0);
    b.footprints[1].at = (18.0, 10.0);
    b.footprints[1].pads[0].pos = (18.0, 10.0);
    let wall = vec![(8.0, 0.0), (12.0, 0.0), (12.0, 20.0), (8.0, 20.0)];
    b.keepouts = vec![
        Keepout { layer: "F.Cu".into(), points: wall.clone(), tracks: true, vias: true },
        Keepout { layer: "B.Cu".into(), points: wall, tracks: true, vias: true },
    ];
    let report = route(&mut b, &opts(), None).unwrap();
    assert!(!report.pass(), "a full-height keepout must block the only path: {report:?}");
}
