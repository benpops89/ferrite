pub mod cli;
pub mod parts_bin;
pub mod pcb;
pub mod raster;
pub mod compile;
pub mod design;
pub mod error;

use clap::Parser;
use cli::{Cli, Command};
use error::Result;

pub fn run() -> Result<()> {
    let args = Cli::parse();
    dispatch(args)
}

fn dispatch(args: Cli) -> Result<()> {
    match args.command {
        Command::New { design, bin, out } => cmd_new(&design, &bin, &out, args.json),
        Command::Place { .. } => unimplemented!("ferrite place"),
        Command::Route { .. } => unimplemented!("ferrite route"),
        Command::Gate { .. } => unimplemented!("ferrite gate"),
        Command::Export { .. } => unimplemented!("ferrite export"),
        Command::Parts { .. } => unimplemented!("ferrite parts"),
        Command::Skills { .. } => unimplemented!("ferrite skills"),
        Command::ExportDataset { .. } => unimplemented!("ferrite export-dataset"),
    }
}

fn cmd_new(design: &std::path::Path, bin: &std::path::Path, out: &std::path::Path, json: bool) -> Result<()> {
    let parts = parts_bin::load_bin(bin)?;
    let spec = design::load_design(design)?;
    let compiled = compile::compile(&spec, &parts)?;

    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(out, &compiled.board_text)?;
    let md_path = out.with_file_name("NETLIST.md");
    std::fs::write(&md_path, &compiled.netlist_md)?;

    let summary = serde_json::json!({
        "board": out.display().to_string(),
        "netlist_md": md_path.display().to_string(),
        "parts": spec.parts.len(),
        "nets": spec.nets.len(),
        "layers": spec.board.layers,
        "size_mm": [spec.board.width_mm, spec.board.height_mm],
    });
    if json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        println!(
            "compiled {} ({} parts, {} nets, {} layers) -> {}",
            design.display(),
            spec.parts.len(),
            spec.nets.len(),
            spec.board.layers,
            out.display()
        );
    }
    Ok(())
}
