use ferrite::pcb::model::{Board, Footprint, Net, Pad, Rect, Segment};
use ferrite::raster::{board_to_input, board_to_target, mapping, GRID_SIZE};

fn board_with_pad_at(cx: f64, cy: f64) -> Board {
    Board {
        layers: 2,
        outline: Some(Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }),
        nets: vec![
            Net { id: 0, name: "".into() },
            Net { id: 1, name: "SIG".into() },
        ],
        footprints: vec![Footprint {
            reference: "U1".into(),
            at: (cx, cy),
            rot: 0.0,
            pads: vec![Pad {
                number: "1".into(),
                net_id: 1,
                pos: (cx, cy),
                offset: (0.0, 0.0),
                size: (2.0, 2.0),
                layers: vec!["F.Cu".into()],
                drilled: false,
            }],
            courtyard: None,
            dnp: false,
            locked: false,
        }],
        segments: vec![],
        vias: vec![],
        keepouts: Vec::new(),
    }
}

#[test]
fn grid_size_is_256() {
    assert_eq!(GRID_SIZE, 256);
}

#[test]
fn tensor_shapes_and_ranges() {
    let x = board_to_input(&board_with_pad_at(50.0, 50.0)).unwrap();
    assert_eq!(x.shape(), &[3, GRID_SIZE, GRID_SIZE]);
    assert!(x.iter().all(|v| (0.0..=1.0).contains(v)));

    let y = board_to_target(&board_with_pad_at(50.0, 50.0)).unwrap();
    assert_eq!(y.shape(), &[1, GRID_SIZE, GRID_SIZE]);
}

#[test]
fn center_pad_lands_at_center_pixel() {
    let x = board_to_input(&board_with_pad_at(50.0, 50.0)).unwrap();
    assert_eq!(x[[0, 128, 128]], 1.0);
}

#[test]
fn outside_board_is_keepout() {
    let x = board_to_input(&board_with_pad_at(50.0, 50.0)).unwrap();
    assert_eq!(x[[2, 0, 0]], 1.0);
    assert_eq!(x[[2, 128, 128]], 0.0);
}

#[test]
fn board_without_outline_errors() {
    let mut b = board_with_pad_at(50.0, 50.0);
    b.outline = None;
    assert!(board_to_input(&b).is_err());
    assert!(board_to_target(&b).is_err());
}

#[test]
fn preserves_aspect_ratio() {
    let mut b = board_with_pad_at(5.0, 20.0);
    b.outline = Some(Rect { x: 0.0, y: 0.0, w: 10.0, h: 40.0 });
    let (scale, offset) = mapping(&b).unwrap();
    // Uniform scale: the long (40mm) axis spans 240px, the short one 60px.
    assert!((scale * 40.0 - 240.0).abs() < 1e-6);
    assert!((scale * 10.0 - 60.0).abs() < 1e-6);
    // Centred on the square grid.
    assert!((offset.0 - 98.0).abs() < 1e-6);
    assert!((offset.1 - 8.0).abs() < 1e-6);
}

#[test]
fn target_marks_copper() {
    let mut b = board_with_pad_at(50.0, 50.0);
    b.segments.push(Segment {
        start: (50.0, 50.0),
        end: (50.0, 70.0),
        width: 0.25,
        layer: "F.Cu".into(),
        net_id: 1,
    });
    let (scale, offset) = mapping(&b).unwrap();
    let y = board_to_target(&b).unwrap();
    assert!(y[[0, 128, 128]] > 0.0);
    let end_px = (offset.1 + scale * 70.0).round() as usize;
    assert!(y[[0, end_px, 128]] > 0.0);
}

fn two_pad_board(net_id: i32, net_name: &str) -> Board {
    let mut b = board_with_pad_at(20.0, 20.0);
    b.nets.push(Net { id: net_id, name: net_name.into() });
    b.footprints[0].pads.push(Pad {
        number: "2".into(),
        net_id,
        pos: (80.0, 80.0),
        offset: (60.0, 60.0),
        size: (2.0, 2.0),
        layers: vec!["F.Cu".into()],
        drilled: false,
    });
    b
}

#[test]
fn signal_net_adds_ratsnest_density() {
    let x = board_to_input(&two_pad_board(1, "SIG")).unwrap();
    assert!(x[[1, 128, 128]] > 0.0);
}

#[test]
fn gnd_is_excluded_from_ratsnest_density() {
    let x = board_to_input(&two_pad_board(2, "GND")).unwrap();
    assert_eq!(x[[1, 128, 128]], 0.0);
}

#[test]
fn two_layer_board_keeps_power_nets_in_the_ratsnest() {
    // On a 2-layer board GND and 3V3 are routed as traces, so they must still
    // contribute ratsnest density. Only plane boards exclude them.
    let mut b = power_pair_board(2);
    let x = board_to_input(&b).unwrap();
    assert!(x[[1, 128, 128]] > 0.0, "GND ratsnest missing on a 2-layer board");
    b.layers = 2;
}

#[test]
fn four_layer_board_excludes_power_nets() {
    let b = power_pair_board(4);
    let x = board_to_input(&b).unwrap();
    assert_eq!(x[[1, 128, 128]], 0.0, "plane nets should not drive the ratsnest");
}

/// A board whose only net is GND, with two pads on that net.
fn power_pair_board(layers: u8) -> Board {
    let mut b = board_with_pad_at(20.0, 20.0);
    b.layers = layers;
    b.nets = vec![
        Net { id: 0, name: "".into() },
        Net { id: 2, name: "GND".into() },
    ];
    b.footprints[0].pads = vec![
        Pad {
            number: "1".into(),
            net_id: 2,
            pos: (20.0, 20.0),
            offset: (0.0, 0.0),
            size: (2.0, 2.0),
            layers: vec!["F.Cu".into()],
            drilled: false,
        },
        Pad {
            number: "2".into(),
            net_id: 2,
            pos: (80.0, 80.0),
            offset: (60.0, 60.0),
            size: (2.0, 2.0),
            layers: vec!["F.Cu".into()],
            drilled: false,
        },
    ];
    b
}
