use std::path::Path;

use ferrite::dataset::{export_dataset, LayerFilter};

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ferrite-dataset-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn exports_npz_with_right_shapes() {
    let out = tmp("shapes");
    let report = export_dataset(
        Path::new("tests/fixtures/boards"),
        &out,
        LayerFilter::Any,
    )
    .unwrap();

    assert_eq!(report.boards, 1, "only the routed board qualifies: {report:?}");
    let file = out.join("routed.npz");
    assert!(file.exists(), "expected {}", file.display());

    let mut npz = ndarray_npy::NpzReader::new(std::fs::File::open(&file).unwrap()).unwrap();
    let x: ndarray::Array3<f32> = npz.by_name("x").unwrap();
    let y: ndarray::Array3<f32> = npz.by_name("y").unwrap();
    assert_eq!(x.shape(), &[3, 256, 256]);
    assert_eq!(y.shape(), &[1, 256, 256]);
}

#[test]
fn skips_unrouted_board() {
    let out = tmp("skips");
    let report = export_dataset(Path::new("tests/fixtures/boards"), &out, LayerFilter::Any).unwrap();
    assert_eq!(report.skipped.get("too-few-segments").copied(), Some(1));
    assert!(!out.join("sparse.npz").exists());
}

#[test]
fn report_counts_every_board_visited() {
    let out = tmp("visited");
    let report = export_dataset(Path::new("tests/fixtures/boards"), &out, LayerFilter::Any).unwrap();
    assert_eq!(report.visited, 2);
    assert_eq!(report.boards + report.skipped.values().sum::<usize>(), report.visited);
}

fn write_board(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
}

#[test]
fn identical_source_boards_export_once() {
    let dir = tmp("dupe-in");
    let out = tmp("dupe-out");
    let text = std::fs::read_to_string("tests/fixtures/boards/routed.kicad_pcb").unwrap();
    write_board(&dir.join("a.kicad_pcb"), &text);
    write_board(&dir.join("b.kicad_pcb"), &text);

    let report = export_dataset(&dir, &out, LayerFilter::Any).unwrap();

    assert_eq!(report.boards, 1, "{report:?}");
    assert_eq!(report.skipped.get("duplicate-source").copied(), Some(1));
    assert!(out.join("a.npz").exists());
    assert!(!out.join("b.npz").exists());
}

#[test]
fn board_without_a_pad_signal_is_skipped() {
    let dir = tmp("nopad-in");
    let out = tmp("nopad-out");
    let text = std::fs::read_to_string("tests/fixtures/boards/routed.kicad_pcb")
        .unwrap()
        .replace("(at 50 40 90)", "(at -100 -100 0)");
    write_board(&dir.join("offboard.kicad_pcb"), &text);

    let report = export_dataset(&dir, &out, LayerFilter::Any).unwrap();

    assert_eq!(report.boards, 0, "{report:?}");
    assert_eq!(report.skipped.get("no-pad-signal").copied(), Some(1));
    assert!(!out.join("offboard.npz").exists());
}
