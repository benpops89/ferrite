//! The board writer must not copy library-only nodes into embedded footprints.
//!
//! A `.kicad_mod` may carry `(version ...)`, `(generator ...)` and
//! `(generator_version ...)` at its top level. Those are valid in a footprint
//! library file but illegal inside a board's `(footprint ...)`, and KiCad
//! refuses to load the whole board. `compile` must strip them.

use ferrite::pcb::sexp::{self, Node};

fn compile_ok() -> ferrite::compile::CompiledBoard {
    let bin = ferrite::parts_bin::load_bin(std::path::Path::new("tests/fixtures/bin")).unwrap();
    let d =
        ferrite::design::load_design(std::path::Path::new("tests/fixtures/design-ok.json")).unwrap();
    ferrite::design::validate(&d, &bin).unwrap();
    ferrite::compile::compile(&d, &bin).unwrap()
}

#[test]
fn footprints_have_no_library_only_nodes() {
    let out = compile_ok();
    let forms = sexp::parse(&out.board_text).unwrap();
    let Node::List(root) = &forms[0] else { panic!("no root") };
    let illegal = ["version", "generator", "generator_version"];
    let mut seen = 0;
    for item in root {
        if item.head() == Some("footprint") {
            seen += 1;
            let Node::List(children) = item else { continue };
            for child in children {
                let head = child.head().unwrap_or("");
                assert!(
                    !illegal.contains(&head),
                    "footprint keeps illegal `({head} ...)` node"
                );
            }
        }
    }
    assert!(seen > 0, "compiled board has no footprints");
}

#[test]
fn compiled_board_loads_in_kicad_cli() {
    if ferrite::gate::find_kicad_cli().is_err() {
        eprintln!("skipping: no kicad-cli");
        return;
    }
    let out = compile_ok();
    let dir = std::env::temp_dir().join(format!("ferrite-writer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("board.kicad_pcb");
    std::fs::write(&path, &out.board_text).unwrap();
    // Must LOAD and produce a DRC report (it will have unconnected nets: it is
    // unrouted), not fail with "Expecting ... in board".
    let report = ferrite::gate::run_drc(&path).unwrap();
    assert!(report.unconnected_items > 0);
}
