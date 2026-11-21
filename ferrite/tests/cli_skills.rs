use std::path::PathBuf;

#[test]
fn skills_install_writes_into_the_requested_directory() {
    let dir = std::env::temp_dir().join(format!("ferrite-cli-skills-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "skills", "install",
            "--dir", dir.to_str().unwrap(),
            "--local", "--yes", "--json",
        ])
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));

    let skill = PathBuf::from(&dir).join("SKILL.md");
    assert!(skill.exists(), "missing {}", skill.display());
    let body = std::fs::read_to_string(&skill).unwrap();
    assert!(body.contains("Stage 05"));
}

#[test]
fn skills_install_defaults_to_the_cross_agent_path() {
    let dir = std::env::temp_dir().join(format!("ferrite-cli-skills-default-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["skills", "install", "--yes"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));
    assert!(dir.join(".agents/skills/ferrite/SKILL.md").exists());
}

#[test]
fn skills_install_honours_the_claude_target() {
    let dir = std::env::temp_dir().join(format!("ferrite-cli-skills-claude-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["skills", "install", "--target", "claude", "--yes"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));
    assert!(dir.join(".claude/skills/ferrite/SKILL.md").exists());
}
