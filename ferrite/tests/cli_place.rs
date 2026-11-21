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
    assert!(board.contains("(reference J1)") || board.contains("reference J1"));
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
