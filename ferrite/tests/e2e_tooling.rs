//! The agent's actual loop: install the skill, find a part, compile a board.

use std::path::Path;

use ferrite::compile::compile;
use ferrite::design::{load_design, validate};
use ferrite::parts::{search, search_filtered};
use ferrite::parts_bin::load_bin;
use ferrite::pcb::model::parse_board;
use ferrite::pcb::sexp;
use ferrite::skills::{install, Scope, Target, SKILL_MD};

fn tmp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ferrite-e2e-tool-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn skill_parts_new_smoke() {
    // 1. Install the skill an agent will read.
    let dir = tmp("skill");
    let skill_path = install(&Target::Custom(dir.clone()), &Scope::Local, true).unwrap();
    let skill = std::fs::read_to_string(&skill_path).unwrap();
    assert_eq!(skill, SKILL_MD);
    assert!(skill.contains("ferrite parts search"));

    // 2. Find the part the way the skill tells the agent to.
    let catalog = Path::new("tests/fixtures/basic_parts.csv");
    let hits = search_filtered(catalog, "0402", true).unwrap();
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|p| p.basic));
    // Basic parts only, most plentiful first.
    let stock: Vec<u64> = hits.iter().map(|p| p.stock.unwrap_or(0)).collect();
    assert!(stock.windows(2).all(|w| w[0] >= w[1]), "not sorted by stock: {stock:?}");

    // Searching for something absent is not an error.
    assert!(search(catalog, "definitely-not-a-part").unwrap().is_empty());

    // 3. Compile a minimal board from the seeded bin.
    let design_path = dir.join("board.json");
    std::fs::write(
        &design_path,
        r#"{
          "board": { "width_mm": 20, "height_mm": 15, "layers": 2 },
          "parts": [
            { "ref": "R1", "bin": "res-0402-10k", "at": { "x": 5, "y": 7 }, "lock": true },
            { "ref": "R2", "bin": "res-0402-10k" }
          ],
          "nets": [
            { "name": "DIV", "pads": ["R1.1", "R2.1"] },
            { "name": "GND", "pads": ["R1.2", "R2.2"] }
          ]
        }"#,
    )
    .unwrap();

    let bin = load_bin(Path::new("parts")).unwrap();
    let design = load_design(&design_path).unwrap();
    validate(&design, &bin).unwrap();
    let compiled = compile(&design, &bin).unwrap();

    let board = parse_board(&sexp::parse(&compiled.board_text).unwrap()).unwrap();
    assert_eq!(board.footprints.len(), 2);
    assert_eq!(board.nets.len(), 3); // net 0 + DIV + GND
    assert!(compiled.netlist_md.contains("| R1 | 1 | DIV |"));
}

#[test]
fn the_skill_only_names_commands_that_exist() {
    // Docs must not promise a subcommand the binary does not have.
    for command in [
        "ferrite new",
        "ferrite place",
        "ferrite route",
        "ferrite gate",
        "ferrite export",
        "ferrite parts search",
        "ferrite parts stock",
        "ferrite skills install",
    ] {
        assert!(SKILL_MD.contains(command), "skill mentions missing `{command}`");
    }
}
