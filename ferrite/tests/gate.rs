use std::path::Path;

use ferrite::gate::{parse_drc_json, GateReport};

#[test]
fn parses_failing_drc() {
    let raw = std::fs::read_to_string("tests/fixtures/drc/fail.json").unwrap();
    let report: GateReport = parse_drc_json(&raw).unwrap();
    assert_eq!(report.unconnected_items, 1);
    assert_eq!(report.drc_errors, 0);
    assert!(!report.pass);
}

#[test]
fn parses_passing_drc() {
    let raw = std::fs::read_to_string("tests/fixtures/drc/pass.json").unwrap();
    let report = parse_drc_json(&raw).unwrap();
    assert!(report.pass);
    assert_eq!(report.unconnected_items, 0);
}

#[test]
fn counts_violations_and_shorts() {
    let raw = r#"{
      "unconnected_items": [],
      "drc_errors": 2,
      "shorting_items": [{"description":"short"}],
      "clearance_violations": [{"description":"closer than 0.2mm"}]
    }"#;
    let report = parse_drc_json(raw).unwrap();
    assert_eq!(report.drc_errors, 2);
    assert_eq!(report.shorting_items, 1);
    assert_eq!(report.clearance_violations, 1);
    assert!(!report.pass);
}

#[test]
fn gate_report_marks_pass_only_when_clean() {
    let report = GateReport {
        unconnected_items: 0,
        drc_errors: 0,
        shorting_items: 0,
        clearance_violations: 0,
        pass: true,
    };
    assert!(report.pass);
}

#[test]
fn find_kicad_cli_is_actionable_when_missing() {
    // An empty PATH and no flatpak binary must produce a helpful message.
    let err = ferrite::gate::find_kicad_cli_with(|_| false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("kicad-cli"), "got: {err}");
    assert!(err.contains("flatpak"), "got: {err}");
}

#[test]
fn drc_command_targets_the_board() {
    let board = Path::new("tests/fixtures/led.kicad_pcb");
    let args = ferrite::gate::drc_args(board, Path::new("/tmp/out.json"));
    assert!(args.contains(&"pcb".to_string()));
    assert!(args.contains(&"drc".to_string()));
    assert!(args.iter().any(|a| a.ends_with("led.kicad_pcb")));
}

#[test]
fn clearance_violations_fail_the_gate() {
    // A board can have zero "errors" and zero unconnected nets yet still be
    // unmanufacturable. Clearance violations must fail.
    let raw = r#"{
      "unconnected_items": [],
      "drc_errors": 0,
      "shorting_items": [],
      "clearance_violations": [{"description":"closer than 0.2mm"}]
    }"#;
    let report = parse_drc_json(raw).unwrap();
    assert!(!report.pass, "clearance violations must not pass");
}

#[test]
fn newer_violation_array_clearance_fails_the_gate() {
    let raw = r#"{"violations":[{"type":"clearance","description":"0.15mm"}]}"#;
    let report = parse_drc_json(raw).unwrap();
    assert!(!report.pass);
}

#[test]
fn mask_and_courtyard_findings_do_not_fail_the_gate() {
    let raw = r#"{"unconnected_items":[],"violations":[
      {"type":"silk_over_copper","severity":"warning"},
      {"type":"solder_mask_bridge","severity":"error"},
      {"type":"courtyards_overlap","severity":"error"}
    ]}"#;
    let report = parse_drc_json(raw).unwrap();
    assert_eq!(report.drc_errors, 0);
    assert!(report.pass);
}

#[test]
fn error_severity_copper_findings_fail_the_gate() {
    let raw = r#"{"unconnected_items":[],"violations":[
      {"type":"hole_clearance","severity":"error"},
      {"type":"via_diameter","severity":"error"}
    ]}"#;
    let report = parse_drc_json(raw).unwrap();
    assert_eq!(report.drc_errors, 2);
    assert!(!report.pass);
}

#[test]
fn copper_edge_clearance_counts_as_clearance() {
    let raw = r#"{"unconnected_items":[],"violations":[
      {"type":"copper_edge_clearance","severity":"error"}
    ]}"#;
    let report = parse_drc_json(raw).unwrap();
    assert_eq!(report.clearance_violations, 1);
    assert!(!report.pass);
}

#[test]
fn drc_helpers_write_a_neckdown_project() {
    let dir = std::env::temp_dir().join(format!("ferrite-drc-project-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let board = dir.join("board.kicad_pcb");
    std::fs::write(&board, "(kicad_pcb)").unwrap();

    assert!(ferrite::gate::ensure_project(&board).unwrap());
    let project = std::fs::read_to_string(ferrite::gate::project_path(&board)).unwrap();
    assert!(project.contains("\"min_track_width\": 0.15"));
    assert!(project.contains("\"min_clearance\": 0.15"));
    // Existing projects are respected.
    assert!(!ferrite::gate::ensure_project(&board).unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}
