pub mod cli;
pub mod parts_bin;
pub mod pcb;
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
        Command::New { .. } => unimplemented!("ferrite new"),
        Command::Place { .. } => unimplemented!("ferrite place"),
        Command::Route { .. } => unimplemented!("ferrite route"),
        Command::Gate { .. } => unimplemented!("ferrite gate"),
        Command::Export { .. } => unimplemented!("ferrite export"),
        Command::Parts { .. } => unimplemented!("ferrite parts"),
        Command::Skills { .. } => unimplemented!("ferrite skills"),
        Command::ExportDataset { .. } => unimplemented!("ferrite export-dataset"),
    }
}
