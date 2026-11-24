use std::path::Path;

fn compiled_macropad() -> ferrite::pcb::model::Board {
    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(Path::new("tests/fixtures/macropad.json")).unwrap();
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
    for pad in ["1", "10", "22", "33", "42", "43", "44", "48", "49"] {
        assert_eq!(pad_net("U1", pad), net("3V3"), "IOVDD/VREG_VIN pin {pad}");
    }
    for pad in ["23", "45", "50"] {
        assert_eq!(pad_net("U1", pad), net("1V1"), "DVDD/VREG_VOUT pin {pad}");
    }
    assert_eq!(pad_net("U1", "19"), net("GND"), "TESTEN");
    assert_eq!(pad_net("U1", "57"), net("GND"), "exposed pad");
    assert_eq!(pad_net("U1", "56"), net("QSPI_CS"));
    assert_eq!(pad_net("U1", "52"), net("QSPI_SCLK"));
    assert_eq!(pad_net("U1", "53"), net("QSPI_SD0"));
    assert_eq!(pad_net("U1", "55"), net("QSPI_SD1"));
    assert_eq!(pad_net("U1", "54"), net("QSPI_SD2"));
    assert_eq!(pad_net("U1", "51"), net("QSPI_SD3"));
    assert_eq!(pad_net("U1", "47"), net("USB_DP_MCU"));
    assert_eq!(pad_net("U1", "46"), net("USB_DM_MCU"));
    assert_eq!(pad_net("U1", "20"), net("XIN"));
    assert_eq!(pad_net("U1", "21"), net("XOUT"));
    assert_eq!(pad_net("U1", "26"), net("RUN"));
    for (pad, key) in [("2", "KEY1"), ("3", "KEY2"), ("4", "KEY3")] {
        assert_eq!(pad_net("U1", pad), net(key), "GPIO pin {pad}");
    }
    assert_eq!(pad_net("D1", "1"), net("GND"), "LED pad 1 is the cathode");
    assert_eq!(pad_net("D1", "2"), net("LED_A"), "LED pad 2 is the anode");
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
    assert_eq!(pad_net("J1", "B6"), net("USB_DP"), "reversible USB-C needs both D+ pads");
    assert_eq!(pad_net("J1", "A7"), net("USB_DM"));
    assert_eq!(pad_net("J1", "B7"), net("USB_DM"), "reversible USB-C needs both D- pads");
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
    let design = ferrite::design::load_design(Path::new("tests/fixtures/macropad.json")).unwrap();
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
    let design = ferrite::design::load_design(Path::new("tests/fixtures/macropad.json")).unwrap();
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
    assert_eq!(report.drc_errors, 0, "error-level DRC findings remain");
    assert!(report.pass, "gate must pass: {report:?}");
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
    let design = ferrite::design::load_design(Path::new("tests/fixtures/macropad.json")).unwrap();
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
    assert!(
        compiled.board_text.contains("(aux_axis_origin 0 90)"),
        "macropad drill/place origin must be bottom-left"
    );
    std::fs::write(&board_path, ferrite::pcb::sexp::to_string(&forms)).unwrap();
    let before = std::fs::read(&board_path).unwrap();

    ferrite::export::run_export(&board_path, &fab).unwrap();
    assert_eq!(
        before,
        std::fs::read(&board_path).unwrap(),
        "export must not rewrite the routed board"
    );
    let bom = std::fs::read_to_string(fab.join("BOM.csv")).unwrap();
    let cpl = std::fs::read_to_string(fab.join("CPL.csv")).unwrap();
    assert!(bom.contains("U1") && bom.contains("C2040"), "{bom}");
    for socket in ["K1", "K2", "K3"] {
        assert!(!bom.contains(socket), "{socket} must be hand-soldered, not in BOM");
        assert!(!cpl.contains(socket), "{socket} must be hand-soldered, not in CPL");
    }
    assert!(
        cpl.starts_with("Designator,Val,Package,Mid X,Mid Y,Layer,Rotation\n"),
        "CPL must use JLCPCB's template: {cpl}"
    );
    for row in cpl.lines().skip(1) {
        let fields: Vec<&str> = row.split(',').collect();
        assert!(fields.len() >= 7, "bad CPL row: {row}");
        assert_eq!(fields[5], "Top", "front-only CPL: {row}");
        assert!(
            fields[4].parse::<f64>().unwrap() > 0.0,
            "Mid Y must be positive from the board bottom: {row}"
        );
    }
    let c1 = cpl
        .lines()
        .find(|l| l.starts_with("C1,"))
        .expect("C1 in CPL");
    assert!(
        c1.contains(",15.0000,84.7000,"),
        "C1 must sit 84.7 mm up from the bottom-left origin: {c1}"
    );
    for layer in ["macropad-F_Mask.gts", "macropad-B_Mask.gbs", "macropad-F_Cu.gtl"] {
        assert!(fab.join(layer).exists(), "missing fabrication layer {layer}");
    }
    let readme = std::fs::read_to_string(fab.join("README.md")).unwrap();
    assert!(readme.contains("front side only"), "{readme}");
    let zip_path = std::fs::read_dir(&fab)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().and_then(|e| e.to_str()) == Some("zip"))
        .expect("export must write a fab zip");
    let file = std::fs::File::open(&zip_path).unwrap();
    let archive = zip::ZipArchive::new(file).unwrap();
    let names: Vec<String> = archive.file_names().map(str::to_string).collect();
    for wanted in ["BOM.csv", "CPL.csv", "F_Cu.gtl", "F_Mask.gts"] {
        assert!(
            names.iter().any(|n| n.ends_with(wanted)),
            "zip missing {wanted}: {names:?}"
        );
    }
    assert!(
        names.iter().any(|n| n.ends_with(".drl")),
        "zip missing the drill file: {names:?}"
    );
    let in1 = std::fs::read_to_string(fab.join("macropad-In1_Cu.g1")).unwrap();
    assert!(in1.contains("G36"), "In1 plane must be filled in the gerber");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn macropad_netlist_is_fully_dispositioned() {
    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(Path::new("tests/fixtures/macropad.json")).unwrap();
    let report = ferrite::check::check(&design, &bin).unwrap();
    assert!(
        report.ok(),
        "unassigned pads: {:?}; errors: {:?}",
        report.unassigned,
        report.errors
    );
}
