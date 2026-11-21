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
