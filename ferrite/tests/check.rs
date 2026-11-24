use std::path::{Path, PathBuf};

fn bin() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bin")
}

fn design(dir: &Path, extra_no_connect: &str, duplicate: bool) -> PathBuf {
    let path = dir.join("board.json");
    let duplicate_pad = if duplicate {
        r#", "R1.1""#
    } else {
        ""
    };
    let text = format!(
        r#"{{
  "board": {{ "width_mm": 40, "height_mm": 30, "layers": 2 }},
  "parts": [
    {{ "ref": "J1", "bin": "led-0603" }},
    {{ "ref": "R1", "bin": "res-0402" }},
    {{ "ref": "R2", "bin": "res-0402" }}
  ],
  "nets": [
    {{ "name": "3V3", "pads": ["J1.1", "R1.1", "R2.1"] }},
    {{ "name": "GND", "pads": ["J1.2", "R1.2"{duplicate_pad}] }}
  ],
  "no_connect": [{extra_no_connect}]
}}
"#
    );
    std::fs::write(&path, text).unwrap();
    path
}

fn check(design: &Path) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "check",
            "--design",
            design.to_str().unwrap(),
            "--bin",
            bin().to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap()
}

#[test]
fn check_requires_every_pad_to_be_assigned_or_no_connect() {
    let dir = std::env::temp_dir().join(format!("ferrite-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let bare = design(&dir, "", false);
    let output = check(&bare);
    assert!(!output.status.success(), "R2.2 is unassigned");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["unassigned"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p == "R2.2"));

    let declared = design(&dir, "\"R2.2\"", false);
    let output = check(&declared);
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], true);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn check_rejects_a_pad_on_two_nets_and_unknown_no_connect() {
    let dir = std::env::temp_dir().join(format!("ferrite-check-dup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let duplicate = design(&dir, "\"R2.2\"", true);
    let output = check(&duplicate);
    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e.as_str().unwrap().contains("two nets")));

    let bad = design(&dir, "\"R2.3\", \"R2.2\"", false);
    let output = check(&bad);
    assert!(!output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e.as_str().unwrap().contains("does not exist")));
    let _ = std::fs::remove_dir_all(&dir);
}
