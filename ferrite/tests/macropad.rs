use std::path::Path;

fn compiled_macropad() -> ferrite::pcb::model::Board {
    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(Path::new("designs/macropad.json")).unwrap();
    ferrite::design::validate(&design, &bin).unwrap();
    let text = ferrite::compile::compile(&design, &bin).unwrap().board_text;
    ferrite::pcb::model::parse_board(&ferrite::pcb::sexp::parse(&text).unwrap()).unwrap()
}

#[test]
fn rp2040_power_and_qspi_pins_are_wired() {
    let board = compiled_macropad();
    let net = |name: &str| board.nets.iter().find(|n| n.name == name).unwrap().id;
    let pad_net = |fp: &str, pad: &str| {
        board
            .footprints
            .iter()
            .find(|f| f.reference == fp)
            .unwrap()
            .pad(pad)
            .unwrap()
            .net_id
    };
    assert_eq!(pad_net("U1", "1"), net("3V3"));
    assert_eq!(pad_net("U1", "44"), net("3V3"));
    assert_eq!(pad_net("U1", "45"), net("1V1"));
    assert_eq!(pad_net("U1", "56"), net("QSPI_CS"));
    assert_eq!(pad_net("U1", "53"), net("QSPI_SD0"));
    assert_eq!(pad_net("U1", "47"), net("USB_DP_MCU"));
    assert_eq!(pad_net("U1", "20"), net("XIN"));
    assert_eq!(pad_net("K1", "1"), net("KEY1"));
    let k1 = board.footprints.iter().find(|f| f.reference == "K1").unwrap();
    assert!(k1.pad("1").unwrap().layers.iter().any(|l| l == "B.Cu"));
    assert!(k1.dnp, "sockets are hand-soldered");
}

#[test]
fn usb_and_crystal_pins_are_wired() {
    let board = compiled_macropad();
    let net = |name: &str| board.nets.iter().find(|n| n.name == name).unwrap().id;
    let pad_net = |fp: &str, pad: &str| {
        board
            .footprints
            .iter()
            .find(|f| f.reference == fp)
            .unwrap()
            .pad(pad)
            .unwrap()
            .net_id
    };
    assert_eq!(pad_net("J1", "A6"), net("USB_DP"));
    assert_eq!(pad_net("R1", "2"), net("USB_DP_MCU"));
    assert_eq!(pad_net("J1", "A5"), net("CC1"));
    assert_eq!(pad_net("J1", "B5"), net("CC2"));
    assert_eq!(pad_net("Y1", "1"), net("XIN"));
    assert_eq!(pad_net("Y1", "3"), net("XOUT_XTAL"));
    assert_eq!(pad_net("U2", "3"), net("QSPI_SD2"));
    assert_eq!(pad_net("U2", "7"), net("QSPI_SD3"));
    assert_eq!(pad_net("SW1", "1"), net("RUN"));
    assert_eq!(pad_net("SW2", "1"), net("BOOTSEL"));
}

fn routed_macropad() -> Option<ferrite::gate::GateReport> {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return None;
    }
    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(Path::new("designs/macropad.json")).unwrap();
    ferrite::design::validate(&design, &bin).unwrap();
    let compiled = ferrite::compile::compile(&design, &bin).unwrap();
    let mut forms = ferrite::pcb::sexp::parse(&compiled.board_text).unwrap();
    let mut board = ferrite::pcb::model::parse_board(&forms).unwrap();
    let lock: Vec<String> = design
        .parts
        .iter()
        .filter(|p| p.is_locked())
        .map(|p| p.reference.clone())
        .collect();
    ferrite::placer::anneal(
        &mut board,
        &ferrite::placer::PlaceOptions {
            lock,
            no_ml: true,
            seed: 7,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    for fp in &board.footprints {
        ferrite::pcb::write::set_footprint_at(&mut forms, &fp.reference, fp.at.0, fp.at.1, fp.rot)
            .unwrap();
    }
    let existing_segments = board.segments.len();
    let existing_vias = board.vias.len();
    ferrite::router::route_staged(
        &mut board,
        &ferrite::router::RouteOptions {
            layers: ferrite::router::Layers::Four,
            no_ml: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    for seg in board.segments.iter().skip(existing_segments) {
        ferrite::pcb::write::append_segment(&mut forms, seg).unwrap();
    }
    for via in board.vias.iter().skip(existing_vias) {
        ferrite::pcb::write::append_via(&mut forms, via).unwrap();
    }
    let dir = std::env::temp_dir().join(format!("ferrite-macropad-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("macropad.kicad_pcb");
    std::fs::write(&path, ferrite::pcb::sexp::to_string(&forms)).unwrap();
    let report = ferrite::gate::run_drc(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    Some(report)
}

#[test]
fn macropad_has_a_gnd_plane() {
    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(Path::new("designs/macropad.json")).unwrap();
    ferrite::design::validate(&design, &bin).unwrap();
    let text = ferrite::compile::compile(&design, &bin).unwrap().board_text;
    let root = ferrite::pcb::sexp::parse_one(&text).unwrap();
    let zone = root
        .find_all("zone")
        .into_iter()
        .find(|z| z.find("layer").and_then(|l| l.arg_atom(0)) == Some("In1.Cu"))
        .expect("4-layer macropad needs an In1 GND zone");
    assert_eq!(
        zone.find("net_name").and_then(|n| n.arg_atom(0)),
        Some("GND")
    );
}

#[test]
fn macropad_passes_the_absolute_gate() {
    let Some(report) = routed_macropad() else {
        return;
    };
    assert_eq!(report.shorting_items, 0, "shorts remain");
    assert_eq!(report.clearance_violations, 0, "clearance violations remain");
    assert_eq!(report.unconnected_items, 0, "unrouted nets remain");
}

#[test]
fn macropad_exports_front_assembly_without_sockets() {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return;
    }
    let dir = std::env::temp_dir().join(format!("ferrite-macropad-fab-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let board_path = dir.join("macropad.kicad_pcb");
    let fab = dir.join("fab");

    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(Path::new("designs/macropad.json")).unwrap();
    ferrite::design::validate(&design, &bin).unwrap();
    let compiled = ferrite::compile::compile(&design, &bin).unwrap();
    let mut forms = ferrite::pcb::sexp::parse(&compiled.board_text).unwrap();
    let mut board = ferrite::pcb::model::parse_board(&forms).unwrap();
    let lock: Vec<String> = design
        .parts
        .iter()
        .filter(|p| p.is_locked())
        .map(|p| p.reference.clone())
        .collect();
    ferrite::placer::anneal(
        &mut board,
        &ferrite::placer::PlaceOptions {
            lock,
            no_ml: true,
            seed: 7,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    for fp in &board.footprints {
        ferrite::pcb::write::set_footprint_at(&mut forms, &fp.reference, fp.at.0, fp.at.1, fp.rot)
            .unwrap();
    }
    let existing_segments = board.segments.len();
    let existing_vias = board.vias.len();
    ferrite::router::route_staged(
        &mut board,
        &ferrite::router::RouteOptions {
            layers: ferrite::router::Layers::Four,
            no_ml: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    for seg in board.segments.iter().skip(existing_segments) {
        ferrite::pcb::write::append_segment(&mut forms, seg).unwrap();
    }
    for via in board.vias.iter().skip(existing_vias) {
        ferrite::pcb::write::append_via(&mut forms, via).unwrap();
    }
    std::fs::write(&board_path, ferrite::pcb::sexp::to_string(&forms)).unwrap();

    ferrite::export::run_export(&board_path, &fab).unwrap();
    let bom = std::fs::read_to_string(fab.join("BOM.csv")).unwrap();
    let cpl = std::fs::read_to_string(fab.join("CPL.csv")).unwrap();
    assert!(bom.contains("U1") && bom.contains("C2040"), "{bom}");
    for socket in ["K1", "K2", "K3"] {
        assert!(!bom.contains(socket), "{socket} must be hand-soldered, not in BOM");
        assert!(!cpl.contains(socket), "{socket} must be hand-soldered, not in CPL");
    }
    let in1 = std::fs::read_to_string(fab.join("macropad-In1_Cu.g1")).unwrap();
    assert!(in1.contains("G36"), "In1 plane must be filled in the gerber");
    let _ = std::fs::remove_dir_all(&dir);
}
