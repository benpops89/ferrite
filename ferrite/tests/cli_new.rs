#[test]
fn new_writes_board_and_netlist() {
    let dir = std::env::temp_dir().join(format!("ferrite-new-cli-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("board.kicad_pcb");

    let status = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "new",
            "--design",
            "tests/fixtures/design-ok.json",
            "--bin",
            "tests/fixtures/bin",
            "--out",
            out.to_str().unwrap(),
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(status.status.success(), "stderr: {}", String::from_utf8_lossy(&status.stderr));

    let board = std::fs::read_to_string(&out).unwrap();
    assert!(board.contains("(kicad_pcb"));
    assert!(board.contains("(reference J1)") || board.contains("(fp_text reference J1"));
    let md = std::fs::read_to_string(dir.join("NETLIST.md")).unwrap();
    assert!(md.contains("| Ref | Pad | Net |"));
}

#[test]
fn new_reports_bad_pad_without_panicking() {
    let dir = std::env::temp_dir().join(format!("ferrite-new-cli-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "new",
            "--design", "tests/fixtures/design-bad-pad.json",
            "--bin", "tests/fixtures/bin",
            "--out", dir.join("b.kicad_pcb").to_str().unwrap(),
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("D1.99"), "got: {stderr}");
    assert!(!stderr.contains("panicked"), "got: {stderr}");
}
