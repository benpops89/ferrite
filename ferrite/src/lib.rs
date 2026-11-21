pub mod cli;
pub mod ml;
pub mod parts_bin;
pub mod pcb;
pub mod raster;
pub mod compile;
pub mod dataset;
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
        Command::ExportDataset { in_dir, out_dir, layers } => {
            cmd_export_dataset(&in_dir, &out_dir, layers, args.json)
        }
    }
}

fn cmd_export_dataset(
    in_dir: &std::path::Path,
    out_dir: &std::path::Path,
    layers: cli::Layers,
    json: bool,
) -> Result<()> {
    let filter = match layers {
        cli::Layers::Two => dataset::LayerFilter::Two,
        cli::Layers::Four => dataset::LayerFilter::Four,
        cli::Layers::Any => dataset::LayerFilter::Any,
    };
    let report = dataset::export_dataset(in_dir, out_dir, filter)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "visited": report.visited,
            "boards": report.boards,
            "skipped": report.skipped,
            "files": report.files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        }))?);
    } else {
        println!(
            "exported {} of {} boards (skipped: {}) -> {}",
            report.boards,
            report.visited,
            dataset::skip_reason_counts(&report),
            out_dir.display()
        );
    }
    Ok(())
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
