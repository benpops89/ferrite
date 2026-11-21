use std::path::Path;

use ferrite::design::{load_design, validate};
use ferrite::parts_bin::load_bin;

fn bin() -> ferrite::parts_bin::PartsBin {
    load_bin(Path::new("tests/fixtures/bin")).unwrap()
}

#[test]
fn rejects_unknown_ref_pad() {
    let d = load_design(Path::new("tests/fixtures/design-bad-pad.json")).unwrap();
    let err = validate(&d, &bin()).unwrap_err().to_string();
    assert!(err.contains("D1.99"), "got: {err}");
}

#[test]
fn rejects_duplicate_reference() {
    let d = load_design(Path::new("tests/fixtures/design-dup-ref.json")).unwrap();
    let err = validate(&d, &bin()).unwrap_err().to_string();
    assert!(err.contains("R1"), "got: {err}");
}

#[test]
fn rejects_unknown_bin_part() {
    let d = load_design(Path::new("tests/fixtures/design-unknown-bin.json")).unwrap();
    let err = validate(&d, &bin()).unwrap_err().to_string();
    assert!(err.contains("esp32-not-in-bin"), "got: {err}");
}

#[test]
fn rejects_bad_board_spec() {
    let dir = std::env::temp_dir().join("ferrite-design-bad-board");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.json");
    std::fs::write(&path, r#"{"board":{"width_mm":0,"height_mm":30,"layers":5},"parts":[],"nets":[]}"#).unwrap();
    let d = load_design(&path).unwrap();
    assert!(validate(&d, &bin()).is_err());
}

#[test]
fn parses_optional_placement() {
    let dir = std::env::temp_dir().join("ferrite-design-place");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.json");
    std::fs::write(&path, r#"{
      "board":{"width_mm":40,"height_mm":30,"layers":2},
      "parts":[{"ref":"R1","bin":"res-0402","at":{"x":5,"y":6},"lock":true}],
      "nets":[{"name":"N1","pads":["R1.1","R1.2"]}]
    }"#).unwrap();
    let d = load_design(&path).unwrap();
    validate(&d, &bin()).unwrap();
    assert_eq!(d.parts[0].at, Some((5.0, 6.0)));
    assert_eq!(d.parts[0].lock, Some(true));
}
