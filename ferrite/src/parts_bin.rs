//! Curated parts bin: verified `.kicad_mod` footprints + a `parts.json` index.
//!
//! The bin is checked into the repo and grown deliberately. Every entry pairs a
//! real footprint with a JLCPCB part number, so the compiler can never emit a
//! board that references a part nobody can order.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::pcb::sexp::{self, Node};

#[derive(Debug, Clone)]
pub struct BinPart {
    pub name: String,
    pub lcsc: String,
    pub value: String,
    pub package: String,
    pub basic: bool,
    /// Not an orderable component (mounting holes, test points): no LCSC
    /// number, no BOM or CPL line, excluded from pick-and-place by attribute.
    pub mechanical: bool,
    /// Parsed `.kicad_mod` root node (`(module ...)`).
    pub footprint: Node,
}

#[derive(Debug, Clone, Default)]
pub struct PartsBin {
    parts: BTreeMap<String, BinPart>,
}

impl PartsBin {
    pub fn len(&self) -> usize {
        self.parts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<&BinPart> {
        self.parts.get(name)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &BinPart)> {
        self.parts.iter()
    }

    pub fn names(&self) -> Vec<&str> {
        self.parts.keys().map(String::as_str).collect()
    }
}

#[derive(Deserialize)]
struct PartsFile {
    parts: Vec<PartEntry>,
}

#[derive(Deserialize)]
struct PartEntry {
    name: String,
    lcsc: String,
    value: String,
    package: String,
    #[serde(default)]
    basic: bool,
    /// A part with no orderable identity: mounting holes, test points.
    #[serde(default)]
    mechanical: bool,
    footprint: PathBuf,
}

/// Load `parts.json` and every footprint it references from `dir`.
pub fn load_bin(dir: &Path) -> Result<PartsBin> {
    let index_path = dir.join("parts.json");
    let raw = std::fs::read_to_string(&index_path).map_err(|e| {
        Error::msg(format!("cannot read {}: {e}", index_path.display()))
    })?;
    let parsed: PartsFile = serde_json::from_str(&raw)
        .map_err(|e| Error::msg(format!("{} is not valid JSON: {e}", index_path.display())))?;

    let mut parts = BTreeMap::new();
    for entry in parsed.parts {
        let fp_path = dir.join(&entry.footprint);
        let text = std::fs::read_to_string(&fp_path).map_err(|e| {
            Error::msg(format!(
                "part `{}` references {} which cannot be read: {e}",
                entry.name,
                entry.footprint.display()
            ))
        })?;
        let footprint = sexp::parse_one(&text).map_err(|e| {
            Error::msg(format!(
                "part `{}` footprint {} does not parse: {e}",
                entry.name,
                entry.footprint.display()
            ))
        })?;
        if footprint.head() != Some("module") && footprint.head() != Some("footprint") {
            return Err(Error::msg(format!(
                "part `{}` footprint {} is not a `(module ...)` form",
                entry.name,
                entry.footprint.display()
            )));
        }
        if entry.lcsc.trim().is_empty() && !entry.mechanical {
            return Err(Error::msg(format!(
                "part `{}` has no LCSC number; mark it `\"mechanical\": true` if it is not an \
                 orderable component (a mounting hole, a test point)",
                entry.name
            )));
        }
        let name = entry.name.clone();
        let part = BinPart {
            name: entry.name,
            lcsc: entry.lcsc,
            value: entry.value,
            package: entry.package,
            basic: entry.basic,
            mechanical: entry.mechanical,
            footprint,
        };
        if parts.insert(name.clone(), part).is_some() {
            return Err(Error::msg(format!("duplicate part name `{name}` in bin")));
        }
    }

    Ok(PartsBin { parts })
}

/// The parsed footprint for a bin entry, if present.
pub fn footprint_for<'a>(bin: &'a PartsBin, name: &str) -> Option<&'a Node> {
    bin.get(name).map(|p| &p.footprint)
}
