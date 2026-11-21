//! Offline JLCPCB parts catalogue: download once, search locally.
//!
//! The JLCPCB Open Platform API has no search endpoint, so search must run
//! against a local snapshot. We use the auto-refreshed Basic+Preferred CSV from
//! `cdfer/jlcpcb-parts-database`: small enough to keep in a user cache, and it
//! steers every choice toward parts with no assembly loading fee.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{Error, Result};

/// The pinned Basic + Preferred catalogue.
pub const CATALOG_URL: &str =
    "https://cdfer.github.io/jlcpcb-parts-database/jlcpcb-basic-preferred-parts.csv";

/// Where the catalogue lives in the user cache.
pub fn default_cache_path() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(|| PathBuf::from(".cache"))
        .join("ferrite")
        .join("jlcpcb-parts.csv")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JlcPart {
    pub lcsc: String,
    pub value: String,
    pub package: String,
    pub basic: bool,
    pub stock: Option<u64>,
}

impl JlcPart {
    pub fn basic_label(&self) -> &'static str {
        if self.basic {
            "Basic"
        } else {
            "Extended"
        }
    }

    pub fn label(&self) -> String {
        format!(
            "{}  {}  {}  {}",
            self.lcsc,
            self.value,
            self.package,
            self.basic_label()
        )
    }
}

/// Download the catalogue and atomically replace `target`.
///
/// A failed download leaves any existing cache byte-identical: we write to a
/// temporary file first, so a partial fetch can never be mistaken for a catalog.
pub fn refresh(target: &Path) -> Result<PathBuf> {
    let body = fetch(CATALOG_URL)?;
    refresh_from_bytes(body.as_bytes(), target)
}

/// Copy a local catalogue into place, atomically. Used by tests and by callers
/// who fetch the CSV some other way.
pub fn refresh_to(source: &Path, target: &Path) -> Result<PathBuf> {
    let bytes = std::fs::read(source).map_err(|e| {
        Error::msg(format!(
            "cannot read parts catalogue source {}: {e}",
            source.display()
        ))
    })?;
    refresh_from_bytes(&bytes, target)
}

fn refresh_from_bytes(bytes: &[u8], target: &Path) -> Result<PathBuf> {
    if bytes.is_empty() {
        return Err(Error::msg("refusing to install an empty parts catalogue"));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = target.with_extension("csv.tmp");
    std::fs::write(&tmp, bytes)
        .map_err(|e| Error::msg(format!("cannot write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, target)
        .map_err(|e| Error::msg(format!("cannot replace {}: {e}", target.display())))?;
    Ok(target.to_path_buf())
}

fn fetch(url: &str) -> Result<String> {
    let response = ureq::get(url)
        .call()
        .map_err(|e| Error::msg(format!("cannot download the parts catalogue: {e}")))?;
    response
        .into_string()
        .map_err(|e| Error::msg(format!("cannot read the parts catalogue response: {e}")))
}

/// Load every row of the catalogue.
pub fn load_all(cache: &Path) -> Result<Vec<JlcPart>> {
    let text = std::fs::read_to_string(cache).map_err(|_| {
        Error::msg(format!(
            "no JLCPCB parts catalogue at {}. Run `ferrite parts refresh` once to download it.",
            cache.display()
        ))
    })?;
    Ok(parse_csv(&text))
}

/// Case-insensitive substring search over value, package and LCSC number.
pub fn search(cache: &Path, query: &str) -> Result<Vec<JlcPart>> {
    search_filtered(cache, query, false)
}

/// Search, optionally keeping only JLCPCB Basic parts.
pub fn search_filtered(cache: &Path, query: &str, basic_only: bool) -> Result<Vec<JlcPart>> {
    let needle = query.to_lowercase();
    let all = load_all(cache)?;
    let mut hits: Vec<JlcPart> = all
        .into_iter()
        .filter(|p| !basic_only || p.basic)
        .filter(|p| {
            p.value.to_lowercase().contains(&needle)
                || p.package.to_lowercase().contains(&needle)
                || p.lcsc.to_lowercase().contains(&needle)
        })
        .collect();
    // Basic parts first, then the most plentiful stock.
    hits.sort_by(|a, b| {
        b.basic
            .cmp(&a.basic)
            .then(b.stock.unwrap_or(0).cmp(&a.stock.unwrap_or(0)))
            .then(a.lcsc.cmp(&b.lcsc))
    });
    Ok(hits)
}

fn parse_csv(text: &str) -> Vec<JlcPart> {
    let mut lines = text.lines();
    let Some(header) = lines.next() else {
        return Vec::new();
    };
    let columns: Vec<String> = split_csv(header)
        .into_iter()
        .map(|c| c.trim().to_lowercase())
        .collect();
    let index = |name: &str| columns.iter().position(|c| c == name);
    let (lcsc_i, value_i, package_i, stock_i, type_i) = (
        index("lcsc"),
        index("model").or_else(|| index("value")).or_else(|| index("description")),
        index("package"),
        index("stock"),
        index("type").or_else(|| index("librarytype")),
    );

    let mut parts = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_csv(line);
        let pick = |i: Option<usize>| -> String {
            i.and_then(|i| fields.get(i)).cloned().unwrap_or_default()
        };
        let lcsc = pick(lcsc_i);
        if lcsc.is_empty() {
            continue;
        }
        let type_label = pick(type_i).to_lowercase();
        let basic = type_label.contains("basic") && !type_label.contains("extended");
        let stock = pick(stock_i).trim().parse::<u64>().ok();
        parts.push(JlcPart {
            lcsc,
            value: pick(value_i),
            package: pick(package_i),
            basic,
            stock,
        });
    }
    parts
}

/// Split one CSV line, honouring double-quoted fields and doubled quotes.
fn split_csv(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => out.push(std::mem::take(&mut field)),
            other => field.push(other),
        }
    }
    out.push(field);
    out
}
