pub mod cli;
pub mod export;
pub mod gate;
pub mod ml;
pub mod parts_bin;
pub mod parts;
pub mod pcb;
pub mod placer;
pub mod raster;
pub mod router;
pub mod skills;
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
        Command::Place {
            r#in,
            out,
            lock,
            lock_existing,
            warm_start,
            no_ml,
            seed,
        } => cmd_place(
            &r#in,
            out.as_deref(),
            &lock,
            lock_existing,
            warm_start,
            no_ml,
            seed,
            args.json,
        ),
        Command::Route {
            r#in,
            out,
            layers,
            incremental,
            net,
            no_ml,
        } => cmd_route(&r#in, out.as_deref(), layers, incremental, net, no_ml, args.json),
        Command::Gate { r#in } => cmd_gate(&r#in, args.json),
        Command::Export { r#in, out } => cmd_export(&r#in, &out, args.json),
        Command::Parts { command } => match command {
            cli::PartsCommand::Refresh => {
                let cache = parts::default_cache_path();
                let written = parts::refresh(&cache)?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
                        "cache": written.display().to_string(),
                    }))?);
                } else {
                    println!("downloaded JLCPCB Basic+Preferred catalogue -> {}", written.display());
                }
                Ok(())
            }
            cli::PartsCommand::Search { query, basic_only } => {
                let cache = parts::default_cache_path();
                let hits = parts::search_filtered(&cache, &query, basic_only)?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&hits)?);
                } else if hits.is_empty() {
                    println!("no parts matched `{query}`");
                } else {
                    for part in hits.iter().take(25) {
                        println!("{}", part.label());
                    }
                    if hits.len() > 25 {
                        println!("... {} more", hits.len() - 25);
                    }
                }
                Ok(())
            }
            cli::PartsCommand::Stock { lcsc } => {
                let cache = parts::default_cache_path();
                let report = parts::stock(&cache, &lcsc)?;
                if args.json {
                    println!("{}", serde_json::to_string_pretty(&report)?);
                } else {
                    println!("{}", report.summary());
                }
                Ok(())
            }
        },
        Command::Skills { command } => match command {
            cli::SkillsCommand::Install {
                target,
                global,
                local,
                dir,
                yes,
            } => cmd_skills_install(target, global, local, dir, yes, args.json),
        },
        Command::ExportDataset { in_dir, out_dir, layers } => {
            cmd_export_dataset(&in_dir, &out_dir, layers, args.json)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn cmd_place(
    input: &std::path::Path,
    out: Option<&std::path::Path>,
    lock: &[String],
    lock_existing: bool,
    warm_start: bool,
    no_ml: bool,
    seed: u64,
    json: bool,
) -> Result<()> {
    let text = std::fs::read_to_string(input)?;
    let mut forms = pcb::sexp::parse(&text)?;
    let mut board = pcb::model::parse_board(&forms)?;

    let opts = placer::PlaceOptions {
        lock: lock.to_vec(),
        lock_existing,
        warm_start,
        seed,
        no_ml,
        ..Default::default()
    };

    let model = ml::load_model(no_ml)?;
    let report = placer::anneal(&mut board, &opts, model.as_ref().map(|m| m as &dyn ml::DensityModel))?;

    for fp in &board.footprints {
        pcb::write::set_footprint_at(&mut forms, &fp.reference, fp.at.0, fp.at.1, fp.rot)?;
        pcb::write::rewrite_pad_offsets(&mut forms, &fp.reference)?;
    }

    if let Some(out_path) = out {
        std::fs::write(out_path, pcb::sexp::to_string(&forms))?;
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "overlaps": report.overlaps,
            "edge_overflows": report.edge_overflows,
            "hpwl_mm": report.hpwl_mm,
            "hotspot": report.hotspot,
            "max_displacement_mm": report.max_displacement_mm,
            "out": out.map(|p| p.display().to_string()),
        }))?);
    } else {
        println!(
            "placed {} footprints: {} overlaps, {} edge overflows, HPWL {:.2} mm",
            board.footprints.len(),
            report.overlaps,
            report.edge_overflows,
            report.hpwl_mm
        );
    }
    Ok(())
}

fn cmd_skills_install(
    target: Option<cli::SkillTarget>,
    global: bool,
    local: bool,
    dir: Option<std::path::PathBuf>,
    yes: bool,
    json: bool,
) -> Result<()> {
    let scope = if global {
        skills::Scope::Global
    } else {
        let _ = local;
        skills::Scope::Local
    };

    let mut scope = scope;
    let mut target = match (dir, target) {
        (Some(path), _) => Some(skills::Target::Custom(path)),
        (None, Some(cli::SkillTarget::Claude)) => Some(skills::Target::Claude),
        (None, Some(cli::SkillTarget::Cursor)) => Some(skills::Target::Cursor),
        (None, Some(cli::SkillTarget::Agents)) => Some(skills::Target::Agents),
        (None, None) => None,
    };

    // Only ask when a human is at a terminal and nothing was specified.
    if !yes && target.is_none() && !global && !local {
        if let Some((t, s)) = skills::prompt()? {
            target = Some(t);
            scope = s;
        }
    }

    let target = target.unwrap_or(skills::Target::Agents);
    let written = skills::install(&target, &scope, yes)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "installed": written.display().to_string(),
            "bytes": skills::SKILL_MD.len(),
        }))?);
    } else {
        println!("installed ferrite skill -> {}", written.display());
        println!("Tell your agent to read that file before designing a board.");
    }
    Ok(())
}

fn cmd_export(input: &std::path::Path, out: &std::path::Path, json: bool) -> Result<()> {
    let report = export::run_export(input, out)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "out": out.display().to_string(),
            "files": report.files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>(),
        }))?);
    } else {
        println!("wrote {} fab file(s) to {}", report.files.len(), out.display());
        for file in &report.files {
            println!("  {}", file.display());
        }
    }
    Ok(())
}

fn cmd_gate(input: &std::path::Path, json: bool) -> Result<()> {
    let report = gate::run_drc(input)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "board": input.display().to_string(),
            "unconnected_items": report.unconnected_items,
            "drc_errors": report.drc_errors,
            "shorting_items": report.shorting_items,
            "clearance_violations": report.clearance_violations,
            "pass": report.pass,
        }))?);
    } else if report.pass {
        println!("DRC clean: 0 errors, 0 unconnected nets");
    } else {
        println!(
            "DRC failed: {} error(s), {} unconnected, {} short(s), {} clearance",
            report.drc_errors,
            report.unconnected_items,
            report.shorting_items,
            report.clearance_violations
        );
    }
    if !report.pass {
        std::process::exit(1);
    }
    Ok(())
}

fn cmd_route(
    input: &std::path::Path,
    out: Option<&std::path::Path>,
    layers: cli::Layers,
    incremental: bool,
    only_net: Option<String>,
    no_ml: bool,
    json: bool,
) -> Result<()> {
    let text = std::fs::read_to_string(input)?;
    let mut forms = pcb::sexp::parse(&text)?;
    let mut board = pcb::model::parse_board(&forms)?;

    let opts = router::RouteOptions {
        layers: if layers.count() == 4 {
            router::Layers::Four
        } else {
            router::Layers::Two
        },
        incremental,
        only_net,
        no_ml,
        ..Default::default()
    };

    let model = ml::load_model(no_ml)?;
    let existing_segments = board.segments.len();
    let existing_vias = board.vias.len();
    let report = router::route(
        &mut board,
        &opts,
        model.as_ref().map(|m| m as &dyn ml::DensityModel),
    )?;

    for seg in board.segments.iter().skip(existing_segments) {
        pcb::write::append_segment(&mut forms, seg)?;
    }
    for via in board.vias.iter().skip(existing_vias) {
        pcb::write::append_via(&mut forms, via)?;
    }

    if let Some(out_path) = out {
        std::fs::write(out_path, pcb::sexp::to_string(&forms))?;
    }

    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "routed": report.routed,
            "unrouted": report.unrouted.iter().map(|u| serde_json::json!({
                "net": u.net,
                "bottleneck": [u.bottleneck.0, u.bottleneck.1],
            })).collect::<Vec<_>>(),
            "vias": report.vias,
            "plane_vias": report.plane_vias,
            "wirelength_mm": report.wirelength_mm,
            "pass": report.pass(),
        }))?);
    } else {
        println!(
            "routed {} net(s): {} via(s), {:.1} mm copper, {} unrouted",
            report.routed,
            report.vias + report.plane_vias,
            report.wirelength_mm,
            report.unrouted.len()
        );
        for u in &report.unrouted {
            println!(
                "  unrouted {} at ({:.2}, {:.2})",
                u.net, u.bottleneck.0, u.bottleneck.1
            );
        }
    }
    Ok(())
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
