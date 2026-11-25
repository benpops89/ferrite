//! Mechanical parts: mounting holes are in the bin and on the board, but they
//! are not components — no LCSC number, no BOM line, no pick-and-place row.

use std::path::PathBuf;

use ferrite::export::bom_lines;
use ferrite::parts_bin::load_bin;
use ferrite::pcb::sexp;

const HOLE: &str = r#"(footprint "MountingHole_2.2mm_M2"
    (version 20240108)
    (generator "pcbnew")
    (layer "F.Cu")
    (attr exclude_from_pos_files exclude_from_bom)
    (property "Reference" "REF**" (at 0 1.5 0) (layer "F.SilkS"))
    (property "Value" "MountingHole" (at 0 2.5 0) (layer "F.Fab"))
    (pad "" np_thru_hole circle (at 0 0) (size 2.2 2.2) (drill 2.2) (layers "F&B.Cu" "*.Mask")))"#;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("footprints")).unwrap();
    std::fs::write(dir.join("footprints/hole.kicad_mod"), HOLE).unwrap();
    std::fs::copy(
        "tests/fixtures/bin/footprints/res_0402.kicad_mod",
        dir.join("footprints/res.kicad_mod"),
    )
    .unwrap();
    dir
}

fn design(dir: &std::path::Path) -> PathBuf {
    let path = dir.join("board.json");
    std::fs::write(
        &path,
        r#"{
          "board": { "width_mm": 20, "height_mm": 20, "layers": 2 },
          "parts": [
            { "ref": "H1", "bin": "mounting-hole-m2", "at": { "x": 5, "y": 5 }, "lock": true },
            { "ref": "R1", "bin": "res-0402", "at": { "x": 12, "y": 5 }, "lock": true }
          ],
          "nets": [ { "name": "GND", "pads": ["R1.1", "R1.2"] } ]
        }"#,
    )
    .unwrap();
    path
}

#[test]
fn a_mechanical_part_is_not_a_bom_line() {
    let dir = scratch("ferrite-mechanical-bom");
    std::fs::write(
        dir.join("parts.json"),
        r#"{"parts":[
            {"name":"mounting-hole-m2","mechanical":true,"lcsc":"","value":"MountingHole","package":"2.2mm","basic":false,"footprint":"footprints/hole.kicad_mod"},
            {"name":"res-0402","lcsc":"C25744","value":"10k","package":"0402","basic":true,"footprint":"footprints/res.kicad_mod"}
        ]}"#,
    )
    .unwrap();

    let bin = load_bin(&dir).unwrap();
    let design = ferrite::design::load_design(&design(&dir)).unwrap();
    let compiled = ferrite::compile::compile(&design, &bin).unwrap();

    assert!(
        compiled.board_text.contains("exclude_from_bom"),
        "mechanical part must carry KiCad's exclude_from_bom attribute:\n{}",
        compiled.board_text
    );
    assert!(
        compiled.board_text.contains("exclude_from_pos_files"),
        "mechanical part must stay out of the placement file"
    );

    let root = sexp::parse(&compiled.board_text).unwrap().remove(0);
    let refs: Vec<String> = bom_lines(&root)
        .iter()
        .flat_map(|line| line.references.clone())
        .collect();
    assert_eq!(refs, vec!["R1".to_string()], "the hole must not reach the BOM");
}
