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
