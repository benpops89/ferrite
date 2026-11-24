use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

#[test]
fn place_removes_overlaps_and_writes_board() {
    let dir = std::env::temp_dir().join(format!("ferrite-place-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("placed.kicad_pcb");

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "place",
            "--in", fixture("two-overlapping.kicad_pcb").to_str().unwrap(),
            "--out", out.to_str().unwrap(),
            "--lock", "J1",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));

    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["overlaps"], 0);
    assert_eq!(report["edge_overflows"], 0);

    let board = std::fs::read_to_string(&out).unwrap();
    let parsed = ferrite::pcb::model::parse_board(&ferrite::pcb::sexp::parse(&board).unwrap()).unwrap();
    assert!(parsed.footprints.iter().any(|f| f.reference == "J1"));
}

#[test]
fn place_without_out_leaves_input_untouched() {
    let dir = std::env::temp_dir().join(format!("ferrite-place-cli-in-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("in.kicad_pcb");
    std::fs::copy(fixture("two-overlapping.kicad_pcb"), &input).unwrap();
    let before = std::fs::read_to_string(&input).unwrap();

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["place", "--in", input.to_str().unwrap(), "--lock", "J1"])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(before, std::fs::read_to_string(&input).unwrap());
}

#[test]
fn place_uses_an_external_model_and_reports_the_hotspot() {
    let dir = std::env::temp_dir().join(format!("ferrite-place-ml-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("placed.kicad_pcb");
    let model = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/congestion_tiny.onnx");

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "place",
            "--in", fixture("two-overlapping.kicad_pcb").to_str().unwrap(),
            "--out", out.to_str().unwrap(),
            "--lock", "J1",
            "--json",
        ])
        .env("FERRITE_MODEL_PATH", model)
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["overlaps"], 0);
    assert!(report["hotspot"].as_f64().unwrap() > 0.0, "prior was not consulted: {report}");
}

#[test]
fn place_ignores_the_model_with_no_ml() {
    let dir = std::env::temp_dir().join(format!("ferrite-place-noml-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let model = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/congestion_tiny.onnx");

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "place",
            "--in", fixture("two-overlapping.kicad_pcb").to_str().unwrap(),
            "--out", dir.join("p.kicad_pcb").to_str().unwrap(),
            "--lock", "J1", "--no-ml", "--json",
        ])
        .env("FERRITE_MODEL_PATH", model)
        .output()
        .unwrap();
    assert!(result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["hotspot"].as_f64().unwrap(), 0.0, "--no-ml must not consult the model");
}

#[test]
fn place_honours_locked_footprints_without_flags() {
    let dir = std::env::temp_dir().join(format!("ferrite-place-locked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let board = dir.join("board.kicad_pcb");
    let out = dir.join("placed.kicad_pcb");
    let design = fixture("design-ok.json");
    let bin = fixture("bin");
    assert!(std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["new", "--design", design.to_str().unwrap(), "--bin", bin.to_str().unwrap(), "--out", board.to_str().unwrap()])
        .status().unwrap().success());
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["place", "--in", board.to_str().unwrap(), "--out", out.to_str().unwrap(), "--no-ml", "--seed", "7"])
        .output().unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));

    let text = std::fs::read_to_string(&out).unwrap();
    let parsed = ferrite::pcb::model::parse_board(&ferrite::pcb::sexp::parse(&text).unwrap()).unwrap();
    let j1 = parsed.footprints.iter().find(|f| f.reference == "J1").unwrap();
    assert_eq!(j1.at, (2.0, 15.0), "design-locked J1 moved");
}
