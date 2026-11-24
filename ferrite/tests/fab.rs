use std::io::Write;
use std::path::{Path, PathBuf};

use zip::write::FileOptions;

fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
}

fn package(tag: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!(
        "ferrite-fab-check-{}-{tag}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("fab")).unwrap();
    let board_path = dir.join("board.kicad_pcb");

    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let design = ferrite::design::load_design(Path::new("tests/fixtures/macropad.json")).unwrap();
    let compiled = ferrite::compile::compile(&design, &bin).unwrap();
    std::fs::write(&board_path, &compiled.board_text).unwrap();
    let root = ferrite::pcb::sexp::parse_one(&compiled.board_text).unwrap();
    let board = ferrite::pcb::model::parse_board(&ferrite::pcb::sexp::parse(&compiled.board_text).unwrap()).unwrap();
    let outline = board.outline.unwrap();

    let bom = ferrite::export::jlc_bom_csv(&ferrite::export::bom_lines(&root));
    let mut cpl = String::from("Designator,Val,Package,Mid X,Mid Y,Layer,Rotation\n");
    for fp in board.footprints.iter().filter(|f| !f.dnp) {
        cpl.push_str(&format!(
            "{},value,package,{:.4},{:.4},Top,0\n",
            fp.reference,
            fp.at.0 - outline.x,
            outline.y + outline.h - fp.at.1
        ));
    }
    let readme = "package\n";
    std::fs::write(dir.join("fab/BOM.csv"), &bom).unwrap();
    std::fs::write(dir.join("fab/CPL.csv"), &cpl).unwrap();
    std::fs::write(dir.join("fab/README.md"), readme).unwrap();
    for name in ["board-F_Cu.gtl", "board-B_Mask.gbs", "board-Edge_Cuts.gm1", "board.drl"] {
        std::fs::write(dir.join("fab").join(name), b"x").unwrap();
    }
    write_zip(
        &dir.join("fab/board-fab-2026-11-24.zip"),
        &[
            ("BOM.csv", bom.as_bytes()),
            ("CPL.csv", cpl.as_bytes()),
            ("README.md", readme.as_bytes()),
            ("board-F_Cu.gtl", b"x"),
            ("board-B_Mask.gbs", b"x"),
            ("board-Edge_Cuts.gm1", b"x"),
            ("board.drl", b"x"),
        ],
    );
    (board_path, dir.join("fab"))
}

#[test]
fn fab_check_passes_on_a_valid_package() {
    let (board, fab) = package("valid");
    let report = ferrite::fab::check(&board, &fab).unwrap();
    assert!(report.ok(), "errors: {:?}", report.errors);
    let _ = std::fs::remove_dir_all(board.parent().unwrap());
}

#[test]
fn fab_check_catches_a_shifted_cpl() {
    let (board, fab) = package("shifted");
    let cpl = std::fs::read_to_string(fab.join("CPL.csv")).unwrap();
    let shifted: String = cpl
        .lines()
        .enumerate()
        .map(|(i, line)| {
            if i == 0 {
                format!("{line}\n")
            } else {
                let mut fields: Vec<String> = line.split(',').map(str::to_string).collect();
                fields[4] = format!("{:.4}", fields[4].parse::<f64>().unwrap() + 5.0);
                format!("{}\n", fields.join(","))
            }
        })
        .collect();
    std::fs::write(fab.join("CPL.csv"), shifted).unwrap();
    let report = ferrite::fab::check(&board, &fab).unwrap();
    assert!(!report.ok());
    assert!(
        report.errors.iter().any(|e| e.contains("check the board origin")),
        "{:?}",
        report.errors
    );
    let _ = std::fs::remove_dir_all(board.parent().unwrap());
}

#[test]
fn fab_cli_reports_ok() {
    let (board, fab) = package("cli");
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args([
            "fab",
            "--board",
            board.to_str().unwrap(),
            "--fab",
            fab.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], true);
    let _ = std::fs::remove_dir_all(board.parent().unwrap());
}
