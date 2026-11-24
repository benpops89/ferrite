use std::path::PathBuf;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ferrite-init-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn init_scaffolds_a_project() {
    let root = temp("scaffold");
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["init", "demo", "--root", root.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));
    let project = root.join("demo");
    for file in [
        "brief.md",
        "README.md",
        "docs/SPEC.md",
        "docs/BOM.md",
        "docs/DEVPLAN.md",
        "design/board.json",
        "fab/.gitkeep",
    ] {
        assert!(project.join(file).exists(), "missing {file}");
    }
    let board: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(project.join("design/board.json")).unwrap())
            .unwrap();
    assert!(board["parts"].as_array().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn init_refuses_to_overwrite_and_bad_names() {
    let root = temp("overwrite");
    let run = |name: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
            .args(["init", name, "--root", root.to_str().unwrap()])
            .output()
            .unwrap()
    };
    assert!(run("demo").status.success());
    assert!(!run("demo").status.success(), "second init must fail");
    assert!(!run("Bad Name").status.success(), "names with spaces must fail");
    assert!(!run("../escape").status.success(), "path escapes must fail");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn init_defaults_to_pcb_in_the_current_directory() {
    let root = temp("cwd");
    std::fs::create_dir_all(&root).unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .current_dir(&root)
        .args(["init", "demo", "--json"])
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));
    assert!(root.join("pcb/demo/design/board.json").exists());
    let _ = std::fs::remove_dir_all(&root);
}
