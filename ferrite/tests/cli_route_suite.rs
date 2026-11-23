#[test]
fn route_suite_writes_json_and_compares_against_itself() {
    let dir = std::env::temp_dir().join(format!("ferrite-suite-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("manifest.json");
    let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    std::fs::write(
        &manifest,
        serde_json::json!({
            "version": 1,
            "board_root": fixtures.to_str().unwrap(),
            "boards": [{"name": "led.kicad_pcb", "class": "typical"}]
        })
        .to_string(),
    )
    .unwrap();

    let first = dir.join("first.json");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "route-suite",
            "--manifest",
            manifest.to_str().unwrap(),
            "--out",
            first.to_str().unwrap(),
            "--no-ml",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(first.exists(), "stderr: {}", String::from_utf8_lossy(&out.stderr));

    let second = dir.join("second.json");
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "route-suite",
            "--manifest",
            manifest.to_str().unwrap(),
            "--baseline",
            first.to_str().unwrap(),
            "--out",
            second.to_str().unwrap(),
            "--no-ml",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["summary"]["boards"], 1);
    assert_eq!(report["header"]["retry_budget_ms"], 30000);
}

#[test]
fn route_suite_gate_flag_runs_drc() {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return;
    }
    let dir = std::env::temp_dir().join(format!("ferrite-suite-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = dir.join("manifest.json");
    let fixtures = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    std::fs::write(
        &manifest,
        serde_json::json!({
            "version": 1,
            "board_root": fixtures.to_str().unwrap(),
            "boards": [{"name": "led.kicad_pcb", "class": "typical"}]
        })
        .to_string(),
    )
    .unwrap();

    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "route-suite",
            "--manifest",
            manifest.to_str().unwrap(),
            "--no-ml",
            "--gate",
            "--json",
        ])
        .output()
        .unwrap();
    // The board has an unrouted net, so the gate exits non-zero — but only
    // after emitting the JSON report, which proves the round-trip loaded.
    let report: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("gate run must still emit JSON");
    let drc = &report["boards"][0]["drc"];
    assert!(drc.is_object(), "missing drc field: {report}");
    assert!(
        drc["unconnected_items"].as_u64().unwrap_or(0) > 0,
        "{drc}"
    );
    assert!(!out.status.success());
}
