use clap::{Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "ferrite",
    version,
    about = "PCB compiler: netlist + parts bin -> routed, DRC-clean, JLCPCB-ready board",
    propagate_version = true
)]
pub struct Cli {
    /// Emit machine-readable JSON on stdout.
    #[arg(long, global = true)]
    pub json: bool,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Scaffold a new board project in the sibling `pcb/` workspace
    Init {
        /// Project folder name, e.g. `macropad`.
        name: String,
        /// Workspace root; defaults to `pcb` in the current directory.
        #[arg(long)]
        root: Option<PathBuf>,
    },

    /// Check that every pad is on a net or explicitly no-connect
    Check {
        #[arg(long)]
        design: PathBuf,
        /// Curated parts bin; defaults to `parts` in the current directory.
        #[arg(long, default_value = "parts")]
        bin: PathBuf,
    },

    /// Verify a fabrication package against the routed board
    Fab {
        #[arg(long)]
        board: PathBuf,
        #[arg(long)]
        fab: PathBuf,
    },

    /// Compile a netlist + parts bin into a .kicad_pcb
    New {
        #[arg(long)]
        design: PathBuf,
        /// Curated parts bin; defaults to `parts` in the current directory.
        #[arg(long, default_value = "parts")]
        bin: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },

    /// Simulated-annealing placement
    Place {
        #[arg(long)]
        r#in: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Comma-separated references to keep fixed.
        #[arg(long, value_delimiter = ',')]
        lock: Vec<String>,
        /// Keep every footprint at its current position.
        #[arg(long)]
        lock_existing: bool,
        /// Low-temperature, small-radius local nudging.
        #[arg(long)]
        warm_start: bool,
        #[arg(long)]
        no_ml: bool,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },

    /// Octilinear pathfinder routing
    Route {
        #[arg(long)]
        r#in: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Routing layers; defaults to the board's own layer count.
        #[arg(long, value_enum)]
        layers: Option<Layers>,
        /// Route only the requested nets on top of existing copper.
        #[arg(long)]
        incremental: bool,
        /// Restrict routing to a single net name.
        #[arg(long)]
        net: Option<String>,
        #[arg(long)]
        no_ml: bool,
        /// Route one net at a time, long buses first, then local power.
        #[arg(long)]
        staged: bool,
    },

    /// Run a routing benchmark over a board manifest
    RouteSuite {
        #[arg(long)]
        manifest: PathBuf,
        #[arg(long)]
        baseline: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = Layers::Two)]
        layers: Layers,
        #[arg(long)]
        no_ml: bool,
        #[arg(long, default_value_t = 120_000)]
        timeout_ms: u64,
        #[arg(long, default_value_t = 30_000)]
        route_budget_ms: u64,
        /// Run kicad-cli DRC on every routed board.
        #[arg(long)]
        gate: bool,
    },

    /// Run kicad-cli DRC and report pass/fail
    Gate {
        #[arg(long)]
        r#in: PathBuf,
    },

    /// Export JLCPCB fab files (gerbers, drill, BOM, CPL)
    Export {
        #[arg(long)]
        r#in: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },

    /// JLCPCB parts catalog search
    Parts {
        #[command(subcommand)]
        command: PartsCommand,
    },

    /// Agent skill installer
    Skills {
        #[command(subcommand)]
        command: SkillsCommand,
    },

    /// Rasterize .kicad_pcb boards into .npz training tensors
    ExportDataset {
        #[arg(long)]
        in_dir: PathBuf,
        #[arg(long)]
        out_dir: PathBuf,
        #[arg(long, value_enum, default_value_t = Layers::Any)]
        layers: Layers,
    },
}

#[derive(Subcommand, Debug)]
pub enum PartsCommand {
    /// Download/refresh the JLCPCB Basic+Preferred catalog
    Refresh,
    /// Search the local catalog
    Search {
        query: String,
        #[arg(long)]
        basic_only: bool,
    },
    /// Look up stock for one LCSC part
    Stock { lcsc: String },
}

#[derive(Subcommand, Debug)]
pub enum SkillsCommand {
    /// Install the embedded SKILL.md
    Install {
        #[arg(long, value_enum)]
        target: Option<SkillTarget>,
        #[arg(long, conflicts_with = "local")]
        global: bool,
        #[arg(long)]
        local: bool,
        #[arg(long)]
        dir: Option<PathBuf>,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layers {
    Two,
    Four,
    Any,
}

impl Layers {
    pub fn count(self) -> u8 {
        match self {
            Layers::Two => 2,
            Layers::Four => 4,
            Layers::Any => 0,
        }
    }
}

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillTarget {
    Agents,
    Claude,
    Cursor,
}
