//! The `board.json` netlist: what the agent writes, and what `ferrite new` compiles.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::parts_bin::PartsBin;

#[derive(Debug, Clone, Deserialize)]
pub struct Design {
    pub board: BoardSpec,
    pub parts: Vec<PartSpec>,
    pub nets: Vec<NetSpec>,
    /// Pads that are deliberately unconnected. `ferrite check` fails on any
    /// pad that is neither on a net nor listed here.
    #[serde(default)]
    pub no_connect: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BoardSpec {
    pub width_mm: f64,
    pub height_mm: f64,
    pub layers: u8,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PartSpec {
    #[serde(rename = "ref")]
    pub reference: String,
    pub bin: String,
    /// Explicit placement in millimetres. `None` means "place me".
    #[serde(default, deserialize_with = "de_at")]
    pub at: Option<(f64, f64)>,
    #[serde(default)]
    pub lock: Option<bool>,
    /// Assembled by hand after JLCPCB ships the board; excluded from BOM/CPL.
    #[serde(default)]
    pub hand_solder: Option<bool>,
    /// Board rotation in degrees for a fixed layout (default 0).
    #[serde(default)]
    pub rot: Option<f64>,
}

impl PartSpec {
    pub fn position(&self) -> Option<(f64, f64)> {
        self.at
    }

    pub fn is_locked(&self) -> bool {
        self.lock.unwrap_or(false)
    }

    pub fn is_hand_soldered(&self) -> bool {
        self.hand_solder.unwrap_or(false)
    }

    pub fn rotation(&self) -> f64 {
        self.rot.unwrap_or(0.0)
    }
}

#[derive(Deserialize)]
struct AtObj {
    x: f64,
    y: f64,
}

fn de_at<'de, D>(deserializer: D) -> std::result::Result<Option<(f64, f64)>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<AtObj>::deserialize(deserializer)?;
    Ok(value.map(|a| (a.x, a.y)))
}

#[derive(Debug, Clone, Deserialize)]
pub struct NetSpec {
    pub name: String,
    pub pads: Vec<String>,
}

/// A `REF.pad` reference split into its two parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PadRef {
    pub reference: String,
    pub pad: String,
}

impl PadRef {
    /// Split on the *first* `.`, so pad names containing dots survive.
    pub fn parse(raw: &str) -> Result<Self> {
        let (reference, pad) = raw
            .split_once('.')
            .ok_or_else(|| Error::msg(format!("`{raw}` is not a `REF.pad` reference")))?;
        if reference.is_empty() || pad.is_empty() {
            return Err(Error::msg(format!(
                "`{raw}` is not a `REF.pad` reference"
            )));
        }
        Ok(PadRef {
            reference: reference.to_string(),
            pad: pad.to_string(),
        })
    }
}

pub fn load_design(path: &Path) -> Result<Design> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| Error::msg(format!("cannot read {}: {e}", path.display())))?;
    serde_json::from_str(&raw)
        .map_err(|e| Error::msg(format!("{} is not a valid netlist: {e}", path.display())))
}

/// Check that the netlist only names parts and pads that actually exist.
pub fn validate(design: &Design, bin: &PartsBin) -> Result<()> {
    if !(design.board.width_mm > 0.0 && design.board.height_mm > 0.0) {
        return Err(Error::msg(format!(
            "board dimensions must be positive (got {}x{} mm)",
            design.board.width_mm, design.board.height_mm
        )));
    }
    if design.board.layers != 2 && design.board.layers != 4 {
        return Err(Error::msg(format!(
            "board layers must be 2 or 4 (got {})",
            design.board.layers
        )));
    }

    let mut refs: BTreeSet<&str> = BTreeSet::new();
    for part in &design.parts {
        if part.reference.trim().is_empty() {
            return Err(Error::msg("a part has an empty `ref`"));
        }
        if !refs.insert(part.reference.as_str()) {
            return Err(Error::msg(format!(
                "duplicate reference `{}`",
                part.reference
            )));
        }
        if bin.get(&part.bin).is_none() {
            return Err(Error::msg(format!(
                "part `{}` uses bin entry `{}`, which is not in the parts bin (known: {})",
                part.reference,
                part.bin,
                bin.names().join(", ")
            )));
        }
    }

    if design.nets.is_empty() {
        return Err(Error::msg("netlist has no nets"));
    }

    let mut seen_nets: BTreeSet<&str> = BTreeSet::new();
    for net in &design.nets {
        if net.name.trim().is_empty() {
            return Err(Error::msg("a net has an empty name"));
        }
        if !seen_nets.insert(net.name.as_str()) {
            return Err(Error::msg(format!("duplicate net name `{}`", net.name)));
        }
        for raw in &net.pads {
            let pad_ref = PadRef::parse(raw)?;
            let part = design
                .parts
                .iter()
                .find(|p| p.reference == pad_ref.reference)
                .ok_or_else(|| {
                    Error::msg(format!("net `{}` references unknown part in `{raw}`", net.name))
                })?;
            let bin_part = bin
                .get(&part.bin)
                .ok_or_else(|| Error::msg(format!("unknown bin entry `{}`", part.bin)))?;
            let exists = bin_part
                .footprint
                .find_all("pad")
                .iter()
                .any(|p| p.arg_atom(0) == Some(pad_ref.pad.as_str()));
            if !exists {
                return Err(Error::msg(format!(
                    "pad `{raw}` (net `{}`) does not exist on footprint `{}` (bin `{}`); pads available: {}",
                    net.name,
                    part.bin,
                    part.reference,
                    bin_part
                        .footprint
                        .find_all("pad")
                        .iter()
                        .filter_map(|p| p.arg_atom(0))
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
        if net.pads.len() < 2 {
            return Err(Error::msg(format!(
                "net `{}` has {} pad(s); a net needs at least 2",
                net.name,
                net.pads.len()
            )));
        }
    }

    Ok(())
}
