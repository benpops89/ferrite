use ferrite::suite::{compare, run, summarise, BoardResult, Header, SuiteOptions, SuiteReport};
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ferrite-suite-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_manifest(dir: &Path, root: &Path, names: &[&str]) -> PathBuf {
    let path = dir.join("manifest.json");
    let boards: Vec<serde_json::Value> = names
        .iter()
        .map(|name| serde_json::json!({"name": name, "class": "typical"}))
        .collect();
    std::fs::write(
        &path,
        serde_json::json!({
            "version": 1,
            "board_root": root.to_str().unwrap(),
            "boards": boards,
        })
        .to_string(),
    )
    .unwrap();
    path
}

fn opts() -> SuiteOptions {
    SuiteOptions {
        layers: ferrite::router::Layers::Two,
        no_ml: true,
        timeout_ms: 120_000,
        retry_budget_ms: 0,
        commit: "test".into(),
        command: "test".into(),
        gate: false,
    }
}

fn board(name: &str, fully_routed: bool) -> BoardResult {
    BoardResult {
        name: name.into(),
        class: "typical".into(),
        fully_routed,
        routed: usize::from(fully_routed),
        unrouted_nets: if fully_routed { vec![] } else { vec!["SIG".into()] },
        wirelength_mm: 10.0,
        vias: 0,
        plane_vias: 0,
        runtime_ms: 100,
        timed_out: false,
        passes: 1,
        rips: 0,
        attempts: vec![],
        drc: None,
    }
}

fn report(manifest: &str, boards: Vec<BoardResult>, p90: u64) -> SuiteReport {
    let mut summary = summarise(&boards);
    summary.runtime_p90_ms = p90;
    SuiteReport {
        header: Header {
            commit: "test".into(),
            version: "0.1.0".into(),
            manifest: manifest.into(),
            manifest_path: format!("/tmp/{manifest}"),
            timeout_ms: 120_000,
            retry_budget_ms: 60_000,
            grid_mm: 0.1,
            track_mm: 0.2,
            clearance_mm: 0.2,
            command: "test".into(),
        },
        boards,
        summary,
    }
}

#[test]
fn zero_net_board_counts_as_fully_routed() {
    let b = BoardResult {
        name: "empty".into(),
        class: "sparse".into(),
        fully_routed: true,
        routed: 0,
        unrouted_nets: vec![],
        wirelength_mm: 0.0,
        vias: 0,
        plane_vias: 0,
        runtime_ms: 1,
        timed_out: false,
        passes: 1,
        rips: 0,
        attempts: vec![],
        drc: None,
    };
    let s = summarise(&[b]);
    assert_eq!(s.boards, 1);
    assert_eq!(s.fully_routed, 1);
    assert_eq!(s.partial, 0);
    assert_eq!(s.unrouted_nets, 0);
    assert_eq!(s.runtime_median_ms, 1);
}

#[test]
fn runs_manifest_boards_in_order() {
    let dir = tempdir("order");
    let m = write_manifest(
        &dir,
        &fixtures(),
        &["led.kicad_pcb", "boards/routed.kicad_pcb"],
    );
    let r = run(&m, &opts()).unwrap();
    assert_eq!(r.boards.len(), 2);
    assert_eq!(r.boards[0].name, "led.kicad_pcb");
    assert_eq!(r.boards[1].name, "boards/routed.kicad_pcb");
    assert_eq!(r.summary.boards, 2);
    assert_eq!(r.header.manifest, "manifest.json");
    assert_eq!(r.header.commit, "test");
}

#[test]
fn missing_board_fails_loudly() {
    let dir = tempdir("missing");
    let m = write_manifest(&dir, &fixtures(), &["does-not-exist.kicad_pcb"]);
    let err = run(&m, &opts()).unwrap_err().to_string();
    assert!(err.contains("does-not-exist.kicad_pcb"), "{err}");
    assert!(err.to_lowercase().contains("fetch"), "{err}");
}

#[test]
fn compare_flags_regressions_and_runtime() {
    let base = report("quick.json", vec![board("board_a", true)], 1000);
    let mut current_board = board("board_a", false);
    current_board.timed_out = true;
    let current = report("quick.json", vec![current_board], 2000);
    let violations = compare(&current, &base);
    assert!(violations.iter().any(|v| v.contains("board_a")), "{violations:?}");
    assert!(violations.iter().any(|v| v.contains("timed out")), "{violations:?}");
    assert!(violations.iter().any(|v| v.contains("p90")), "{violations:?}");

    let same = compare(&base, &base);
    assert!(same.is_empty(), "{same:?}");

    let renamed = report("full.json", vec![board("board_a", true)], 1000);
    let violations = compare(&renamed, &base);
    assert!(violations.iter().any(|v| v.contains("manifest")), "{violations:?}");
}

#[test]
fn gate_flag_records_drc_counts_when_kicad_present() {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return;
    }
    let dir = tempdir("gate");
    let m = write_manifest(&dir, &fixtures(), &["led.kicad_pcb"]);
    let mut o = opts();
    o.gate = true;
    let r = run(&m, &o).unwrap();
    let drc = r.boards[0].drc.as_ref().expect("drc missing when gate on");
    assert_eq!(drc.shorting_items, 0);
    assert_eq!(drc.clearance_violations, 0);
    assert!(drc.unconnected_items > 0, "fixture has a dangling net");
}
