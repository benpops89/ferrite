#[test]
fn export_dataset_cli_writes_npz() {
    let out = std::env::temp_dir().join(format!("ferrite-cli-dataset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&out);
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "export-dataset",
            "--in-dir", "tests/fixtures/boards",
            "--out-dir", out.to_str().unwrap(),
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));
    assert!(out.join("routed.npz").exists());
}
