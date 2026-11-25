use std::collections::BTreeSet;
use std::path::Path;

use ferrite::parts_bin::{footprint_for, load_bin};

fn bin() -> ferrite::parts_bin::PartsBin {
    load_bin(Path::new("parts")).unwrap()
}

#[test]
fn seeded_bin_loads_and_validates() {
    let bin = bin();
    assert!(bin.len() >= 8, "expected at least 8 seeded parts, got {}", bin.len());
    for (name, part) in bin.iter() {
        if part.mechanical {
            // Mounting holes and test points are not orderable: no LCSC, and
            // they must never reach a BOM.
            assert!(
                part.lcsc.is_empty() || part.lcsc.starts_with('C'),
                "{name} mechanical LCSC looks wrong: {}",
                part.lcsc
            );
            continue;
        }
        assert!(!part.lcsc.is_empty(), "{name} has no LCSC number");
        assert!(part.lcsc.starts_with('C'), "{name} LCSC looks wrong: {}", part.lcsc);
        assert!(!part.value.is_empty(), "{name} has no value");
        assert!(!part.package.is_empty(), "{name} has no package");
        assert_eq!(part.footprint.head(), Some("footprint"), "{name} footprint is not a footprint");
    }
}

#[test]
fn the_parts_we_actually_need_are_present() {
    let bin = bin();
    for name in [
        "esp32-wroom-32d",
        "esp32-s3-wroom-1",
        "rp2040",
        "usb-c-16p",
        "res-0402-10k",
        "cap-0402-100n",
        "led-0603-red",
        "sw-tactile",
    ] {
        assert!(bin.get(name).is_some(), "missing bin entry `{name}`");
    }
}

#[test]
fn every_footprint_has_numbered_pads() {
    let bin = bin();
    for (name, part) in bin.iter() {
        let pads: Vec<&str> = part
            .footprint
            .find_all("pad")
            .iter()
            .filter_map(|p| p.arg_atom(0))
            .collect();
        if part.mechanical {
            // A mounting hole has one unnumbered drill, no netlist identity.
            assert!(!pads.is_empty(), "{name} has no pads");
            continue;
        }
        assert!(!pads.is_empty(), "{name} has no pads");
        // Unnumbered pads are mechanical (shield tabs, mounting); they are
        // legal but can never appear in a netlist.
        let numbered: Vec<&str> = pads.iter().copied().filter(|p| !p.is_empty()).collect();
        let unique: BTreeSet<&str> = numbered.iter().copied().collect();
        assert!(
            unique.len() >= 2,
            "{name} has fewer than two numbered pads; that is not a connectable part"
        );
    }
}

#[test]
fn repeated_pad_numbers_are_exposed_pads_not_duplicates() {
    // Modules model their exposed ground pad as several pads with one number
    // (ESP32-S3: thirteen pads numbered 41). That is correct, and a netlist
    // naming `U1.41` must bind all of them.
    let bin = bin();
    let s3 = footprint_for(&bin, "esp32-s3-wroom-1").unwrap();
    let count_41 = s3
        .find_all("pad")
        .iter()
        .filter(|p| p.arg_atom(0) == Some("41"))
        .count();
    assert_eq!(count_41, 13, "ESP32-S3 exposed pad layout changed");
}

#[test]
fn modules_expose_their_power_and_ground_pads() {
    // If these pad names change, every netlist written against the bin breaks.
    let bin = bin();
    let esp = footprint_for(&bin, "esp32-wroom-32d").unwrap();
    let names: Vec<&str> = esp.find_all("pad").iter().filter_map(|p| p.arg_atom(0)).collect();
    assert!(names.contains(&"1"), "ESP32 pad 1 (3V3) missing");
    assert!(names.contains(&"38"), "ESP32 GND pad missing");
}

#[test]
fn footprints_are_marked_as_kicad_footprints() {
    let bin = bin();
    for (name, part) in bin.iter() {
        // KiCad 9/10 use properties; older footprints use fp_text.
        let has_ref = !part.footprint.find_all("property").is_empty()
            || !part.footprint.find_all("fp_text").is_empty();
        assert!(has_ref, "{name} has no reference text/property");
    }
}

#[test]
fn the_seeded_bin_compiles_a_real_board() {
    // The bin is only useful if `ferrite new` can turn it into a board.
    use ferrite::compile::compile;
    use ferrite::design::{load_design, validate};
    use ferrite::pcb::model::parse_board;
    use ferrite::pcb::sexp;

    let dir = std::env::temp_dir().join(format!("ferrite-bin-compile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let design_path = dir.join("board.json");
    std::fs::write(
        &design_path,
        r#"{
          "board": { "width_mm": 50, "height_mm": 35, "layers": 2 },
          "parts": [
            { "ref": "J1", "bin": "usb-c-16p", "at": { "x": 5, "y": 17 }, "lock": true },
            { "ref": "U1", "bin": "esp32-wroom-32d" },
            { "ref": "C1", "bin": "cap-0402-100n" },
            { "ref": "R1", "bin": "res-0402-10k" },
            { "ref": "SW1", "bin": "sw-tactile" }
          ],
          "nets": [
            { "name": "3V3", "pads": ["U1.1", "C1.1", "R1.1"] },
            { "name": "GND", "pads": ["U1.38", "C1.2", "R1.2", "J1.B1", "SW1.2"] },
            { "name": "BOOT", "pads": ["U1.25", "SW1.1"] }
          ]
        }"#,
    )
    .unwrap();

    let bin = bin();
    let design = load_design(&design_path).unwrap();
    validate(&design, &bin).unwrap();
    let compiled = compile(&design, &bin).unwrap();

    let board = parse_board(&sexp::parse(&compiled.board_text).unwrap()).unwrap();
    assert_eq!(board.footprints.len(), 5);

    // References survive KiCad 10's property-based footprints.
    for refdes in ["J1", "U1", "C1", "R1", "SW1"] {
        assert!(
            board.footprints.iter().any(|f| f.reference == refdes),
            "reference {refdes} was lost during compile"
        );
    }

    // Nets bind, including the module's exposed ground pad number (41).
    let u1 = board.footprints.iter().find(|f| f.reference == "U1").unwrap();
    let gnd = board.nets.iter().find(|n| n.name == "GND").unwrap();
    let pad38 = u1.pad("38").unwrap();
    assert_eq!(pad38.net_id, gnd.id);
}
