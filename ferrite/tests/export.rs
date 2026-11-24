use std::path::{Path, PathBuf};

use ferrite::export::{bom_lines, export_plan, fab_readme, jlc_bom_csv, BomLine, FabJob};
use ferrite::pcb::sexp;

fn board() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/led.kicad_pcb")
}

#[test]
fn plan_covers_every_fab_artifact() {
    let out = Path::new("/tmp/fab");
    let jobs = export_plan(Path::new("board.kicad_pcb"), out);
    let kinds: Vec<FabJob> = jobs.iter().map(|j| j.kind).collect();
    assert!(kinds.contains(&FabJob::Gerbers));
    assert!(kinds.contains(&FabJob::Drill));
    assert!(kinds.contains(&FabJob::Position));
    assert!(jobs.iter().all(|j| j.args.iter().any(|a| a == "export")));
}

#[test]
fn gerber_and_drill_target_the_output_directory() {
    let out = Path::new("/tmp/fab");
    let jobs = export_plan(Path::new("board.kicad_pcb"), out);
    let gerbers = jobs.iter().find(|j| j.kind == FabJob::Gerbers).unwrap();
    assert!(gerbers.args.iter().any(|a| a.contains("/tmp/fab")));
    let drill = jobs.iter().find(|j| j.kind == FabJob::Drill).unwrap();
    assert!(drill.args.iter().any(|a| a.contains("/tmp/fab")));
}

#[test]
fn export_plan_aligns_every_job_to_the_drill_origin() {
    let jobs = export_plan(Path::new("board.kicad_pcb"), Path::new("/tmp/fab"));
    let gerbers = jobs.iter().find(|j| j.kind == FabJob::Gerbers).unwrap();
    assert!(gerbers.args.iter().any(|a| a == "--use-drill-file-origin"));
    let drill = jobs.iter().find(|j| j.kind == FabJob::Drill).unwrap();
    assert!(drill.args.iter().any(|a| a == "--drill-origin"));
    assert!(drill.args.iter().any(|a| a == "plot"));
    let pos = jobs.iter().find(|j| j.kind == FabJob::Position).unwrap();
    assert!(pos.args.iter().any(|a| a == "--use-drill-file-origin"));
}

#[test]
fn export_plan_has_no_bom_subcommand() {
    let jobs = export_plan(Path::new("board.kicad_pcb"), Path::new("/tmp/fab"));
    assert!(!jobs.iter().any(|j| j.args.iter().any(|a| a == "bom")));
}

#[test]
fn bom_groups_references_and_skips_dnp() {
    let text = std::fs::read_to_string("tests/fixtures/bom.kicad_pcb").unwrap();
    let root = sexp::parse_one(&text).unwrap();
    let lines = bom_lines(&root);
    assert!(lines
        .iter()
        .any(|l| l.value == "10k" && l.references == vec!["R1", "R2"]));
    assert!(!lines
        .iter()
        .any(|l| l.references.iter().any(|r| r.starts_with('K'))));
}

#[test]
fn bom_csv_uses_jlcpcb_columns() {
    let csv = jlc_bom_csv(&[BomLine {
        references: vec!["R1".into(), "R2".into()],
        value: "10k".into(),
        footprint: "R_0402_1005Metric".into(),
        lcsc: "C25744".into(),
    }]);
    assert!(csv.starts_with("Comment,Designator,Footprint,LCSC\n"));
    assert!(csv.contains("10k,\"R1,R2\",R_0402_1005Metric,C25744"));
}

#[test]
fn run_export_reports_produced_files() {
    let dir = std::env::temp_dir().join(format!("ferrite-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Use a stub `kicad-cli` on PATH so the test does not need KiCad installed.
    let stub = dir.join("kicad-cli");
    std::fs::write(
        &stub,
        "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\n\
         case \"$1 $2\" in\n\
           'pcb export') mkdir -p \"$3\" 2>/dev/null; touch \"$3/stub.gbr\" ;;\n\
         esac\nexit 0\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let report = ferrite::export::run_export_with(
        board().as_path(),
        &dir,
        Some(dir.clone()),
    );
    assert!(report.is_ok(), "export failed: {:?}", report.err());
}

#[test]
fn cpl_is_front_only_and_skips_dnp() {
    let jobs = export_plan(Path::new("board.kicad_pcb"), Path::new("/tmp/fab"));
    let pos = jobs.iter().find(|j| j.kind == FabJob::Position).unwrap();
    assert!(pos.args.iter().any(|a| a == "--side"));
    assert!(pos.args.iter().any(|a| a == "front"));
    assert!(pos.args.iter().any(|a| a == "--exclude-dnp"));
}

#[test]
fn fab_readme_does_not_assert_a_surface_finish() {
    // The finish is chosen in the order form, not by the board file: claiming
    // HASL in the package README contradicted the macropad's spec (which calls
    // for ENIG on 0.2 mm USB-C pad gaps) and shipped inside the order zip.
    let text = fab_readme("board.kicad_pcb", 60.0, 70.0, 4);
    assert!(
        !text.contains("HASL"),
        "README still names a surface finish:\n{text}"
    );
    assert!(text.contains("surface finish"), "README should point at the order form");
    assert!(text.contains("60.00 x 70.00 mm"), "README should carry the outline");
}
