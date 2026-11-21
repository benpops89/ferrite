use std::path::PathBuf;

use ferrite::skills::{destination, install, Scope, Target, SKILL_MD};

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ferrite-skills-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn installs_to_expected_path() {
    let dir = tmp("install");
    let dst = install(&Target::Custom(dir.clone()), &Scope::Local, true).unwrap();

    let written = std::fs::read_to_string(&dst).unwrap();
    assert_eq!(written, SKILL_MD, "embedded content is authoritative");
    assert_eq!(dst, dir.join("SKILL.md"));
}

#[test]
fn destination_paths_are_correct() {
    assert_eq!(
        destination(&Target::Agents, &Scope::Local),
        PathBuf::from(".agents/skills/ferrite/SKILL.md")
    );
    assert_eq!(
        destination(&Target::Claude, &Scope::Local),
        PathBuf::from(".claude/skills/ferrite/SKILL.md")
    );
    assert_eq!(
        destination(&Target::Cursor, &Scope::Local),
        PathBuf::from(".cursor/skills/ferrite/SKILL.md")
    );
}

#[test]
fn global_scope_uses_the_home_directory() {
    let global = destination(&Target::Agents, &Scope::Global);
    assert!(global.is_absolute(), "global path must be absolute: {global:?}");
    assert!(global.ends_with(".agents/skills/ferrite/SKILL.md"));
}

#[test]
fn install_is_idempotent_and_overwrites_edits() {
    let dir = tmp("idempotent");
    let first = install(&Target::Custom(dir.clone()), &Scope::Local, true).unwrap();
    std::fs::write(&first, "locally edited").unwrap();
    let second = install(&Target::Custom(dir.clone()), &Scope::Local, true).unwrap();
    assert_eq!(first, second);
    assert_eq!(std::fs::read_to_string(&second).unwrap(), SKILL_MD);
}

#[test]
fn skill_documents_the_eight_stages_and_their_artifacts() {
    for stage in [
        "Stage 01",
        "Stage 02",
        "Stage 03",
        "Stage 04",
        "Stage 05",
        "Stage 06",
        "Stage 07",
        "Stage 08",
    ] {
        assert!(SKILL_MD.contains(stage), "missing {stage}");
    }
    for artifact in [
        "docs/SPEC.md",
        "docs/SUBSYSTEMS.md",
        "docs/BOM.md",
        "design/board.json",
        "design/board.kicad_pcb",
        "fab/",
        "firmware/pins.h",
        "docs/DEVPLAN.md",
    ] {
        assert!(SKILL_MD.contains(artifact), "missing artifact {artifact}");
    }
}

#[test]
fn skill_states_the_geometry_pipeline_and_standing_rules() {
    for needle in [
        "ferrite new",
        "ferrite place",
        "ferrite route",
        "ferrite gate",
        "ferrite export",
        "ferrite parts",
        "human review",
        "DECISIONS.md",
        "CHANGELOG.md",
    ] {
        assert!(SKILL_MD.contains(needle), "missing {needle}");
    }
    assert!(SKILL_MD.to_lowercase().contains("never invent"));
    assert!(SKILL_MD.to_lowercase().contains("never hand-edit"));
}

#[test]
fn skill_has_frontmatter_with_a_name_and_description() {
    assert!(SKILL_MD.starts_with("---"));
    let head = &SKILL_MD[..SKILL_MD.find("\n---").unwrap()];
    assert!(head.contains("name:"));
    assert!(head.contains("description:"));
}
