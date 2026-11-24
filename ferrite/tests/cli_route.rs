use std::path::PathBuf;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

#[test]
fn route_cli_writes_copper_and_reports_json() {
    let dir = std::env::temp_dir().join(format!("ferrite-route-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("routed.kicad_pcb");

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "route",
            "--in", fixture("led.kicad_pcb").to_str().unwrap(),
            "--out", out.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));

    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(report["routed"].as_u64().is_some());
    assert!(report["unrouted"].is_array());

    let board = std::fs::read_to_string(&out).unwrap();
    assert!(board.contains("(segment"));
}

#[test]
fn route_cli_writes_plane_vias_on_four_layers() {
    let dir = std::env::temp_dir().join(format!("ferrite-route-vias-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("routed4.kicad_pcb");

    // design-ok has a 3V3/GND pair, so 4-layer fanout must add vias.
    let design = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/design-ok.json");
    let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bin");
    let board = dir.join("board.kicad_pcb");
    assert!(std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["new", "--design", design.to_str().unwrap(), "--bin", bin.to_str().unwrap(), "--out", board.to_str().unwrap()])
        .status().unwrap().success());

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["route", "--in", board.to_str().unwrap(), "--out", out.to_str().unwrap(), "--layers", "four", "--json"])
        .output().unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(report["plane_vias"].as_u64().unwrap() > 0);

    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("(via"), "plane vias must be written to the board");
}

#[test]
fn route_infers_four_layers_from_the_board() {
    let dir = std::env::temp_dir().join(format!("ferrite-route-infer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let board = dir.join("board.kicad_pcb");
    let out = dir.join("routed.kicad_pcb");
    let design = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/design-4layer.json");
    let bin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bin");
    assert!(std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["new", "--design", design.to_str().unwrap(), "--bin", bin.to_str().unwrap(), "--out", board.to_str().unwrap()])
        .status().unwrap().success());

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["route", "--in", board.to_str().unwrap(), "--out", out.to_str().unwrap(), "--json"])
        .output().unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(
        report["plane_vias"].as_u64().unwrap() > 0,
        "a 4-layer board must route as 4 layers without an explicit flag: {report}"
    );
}
