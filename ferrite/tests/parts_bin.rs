use std::path::Path;

use ferrite::parts_bin::{footprint_for, load_bin};

#[test]
fn loads_bin_and_footprints() {
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    assert_eq!(bin.len(), 2);
    let fp = footprint_for(&bin, "res-0402").unwrap();
    assert_eq!(fp.head(), Some("module"));
    assert_eq!(fp.arg_atom(0), Some("R_0402"));
}

#[test]
fn exposes_part_metadata() {
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    let part = bin.get("led-0603").unwrap();
    assert_eq!(part.lcsc, "C2286");
    assert_eq!(part.package, "0603");
    assert!(part.basic);
    assert_eq!(part.value, "Red LED");
}

#[test]
fn unknown_part_is_none() {
    let bin = load_bin(Path::new("tests/fixtures/bin")).unwrap();
    assert!(footprint_for(&bin, "nope").is_none());
}

#[test]
fn missing_footprint_file_is_an_error() {
    let dir = std::env::temp_dir().join("ferrite-bin-bad");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("parts.json"),
        r#"{"parts":[{"name":"x","lcsc":"C1","value":"v","package":"0402","basic":true,"footprint":"footprints/gone.kicad_mod"}]}"#,
    )
    .unwrap();
    let err = load_bin(&dir).unwrap_err().to_string();
    assert!(err.contains("gone.kicad_mod"), "got: {err}");
}
