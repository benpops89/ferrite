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
    "https://cdfer.github.io/jlcpcb-parts-database/jlcpcb-components-basic-preferred.csv";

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
    let index = |names: &[&str]| -> Option<usize> {
        names
            .iter()
            .find_map(|name| columns.iter().position(|c| c == name))
    };

    // The published catalogue uses lcsc/mfr/package/stock/basic. Older mirrors
    // and hand-made files may use value/model/type; accept both.
    let lcsc_i = index(&["lcsc", "lcsc_part", "part"]);
    let value_i = index(&["mfr", "model", "value", "mpn"]);
    let package_i = index(&["package", "footprint", "case"]);
    let stock_i = index(&["stock", "quantity", "qty"]);
    let basic_i = index(&["basic"]);
    let type_i = index(&["library_type", "type", "librarytype"]);
    let desc_i = index(&["description"]);

    let mut parts = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        let fields = split_csv(line);
        let pick = |i: Option<usize>| -> String {
            i.and_then(|i| fields.get(i))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let lcsc = normalize_lcsc(&pick(lcsc_i));
        if lcsc.is_empty() {
            continue;
        }

        // `basic` is a 0/1 flag; `library_type` is base/expand. Prefer the flag.
        let basic = match basic_i.map(|i| pick(Some(i)).to_lowercase()) {
            Some(flag) if !flag.is_empty() => {
                matches!(flag.as_str(), "1" | "true" | "yes" | "y" | "basic")
            }
            _ => {
                let label = pick(type_i).to_lowercase();
                (label.contains("basic") || label.contains("base"))
                    && !label.contains("extended")
                    && !label.contains("expand")
            }
        };

        let mut value = pick(value_i);
        if value.is_empty() {
            value = pick(desc_i);
        }

        let stock = pick(stock_i).parse::<u64>().ok();
        parts.push(JlcPart {
            lcsc,
            value,
            package: pick(package_i),
            basic,
            stock,
        });
    }
    parts
}

/// LCSC numbers are written `C307331` everywhere except in the published
/// catalogue, which stores bare digits. Normalise on the way in.
pub fn normalize_lcsc(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let upper = trimmed.to_ascii_uppercase();
    if upper.starts_with('C') && upper[1..].chars().all(|c| c.is_ascii_digit()) {
        upper
    } else if upper.chars().all(|c| c.is_ascii_digit()) {
        format!("C{upper}")
    } else {
        upper
    }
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

/// Stock for one part, with the pool it came from named explicitly.
///
/// JLCPCB *assembly* stock (what PCBA draws from) and LCSC *retail* stock are
/// different inventories. A part can read 0 at LCSC and still have millions for
/// assembly, so the two are never merged into one number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StockReport {
    pub lcsc: String,
    /// Live JLCPCB assembly stock, only when an API key is configured.
    pub assembly_stock: Option<u64>,
    /// LCSC retail stock, only when a live source answered.
    pub retail_stock: Option<u64>,
    /// Stock recorded in the downloaded catalogue snapshot.
    pub snapshot_stock: Option<u64>,
    /// `"live-api"` or `"local-db"`.
    pub source: String,
    /// Which inventory the numbers describe.
    pub pool: String,
}

impl StockReport {
    pub fn summary(&self) -> String {
        match self.assembly_stock {
            Some(n) => format!(
                "{}: {n} in JLCPCB assembly stock (live-api)",
                self.lcsc
            ),
            None => format!(
                "{}: snapshot says {:?} (jlcpcb-assembly catalog, local-db); \
                 check live assembly stock before ordering",
                self.lcsc, self.snapshot_stock
            ),
        }
    }
}

/// Look up stock using only what is local.
pub fn stock(cache: &Path, lcsc: &str) -> Result<StockReport> {
    stock_with_key(cache, lcsc, None)
}

/// Look up stock, using the JLCPCB Open Platform API when a key is supplied.
///
/// There is no search endpoint on that API; it answers per-part queries only,
/// which is exactly what this function needs.
pub fn stock_with_key(cache: &Path, lcsc: &str, api_key: Option<&str>) -> Result<StockReport> {
    let all = load_all(cache)?;
    let wanted = normalize_lcsc(lcsc);
    let part = all
        .iter()
        .find(|p| p.lcsc == wanted)
        .ok_or_else(|| {
            Error::msg(format!(
                "`{lcsc}` is not in the local JLCPCB catalogue. \
                 Run `ferrite parts refresh`, or check the LCSC number."
            ))
        })?;

    let key = api_key
        .map(str::to_string)
        .or_else(|| std::env::var("JLCPCB_API_KEY").ok())
        .filter(|k| !k.trim().is_empty());

    match key.and_then(|k| live_assembly_stock(&k, lcsc).ok()) {
        Some(live) => Ok(StockReport {
            lcsc: part.lcsc.clone(),
            assembly_stock: Some(live),
            retail_stock: None,
            snapshot_stock: part.stock,
            source: "live-api".into(),
            pool: "jlcpcb-assembly".into(),
        }),
        None => Ok(StockReport {
            lcsc: part.lcsc.clone(),
            assembly_stock: None,
            retail_stock: None,
            snapshot_stock: part.stock,
            source: "local-db".into(),
            pool: "jlcpcb-assembly".into(),
        }),
    }
}

/// Query the JLCPCB Open Platform for live assembly stock.
fn live_assembly_stock(api_key: &str, lcsc: &str) -> Result<u64> {
    let body = serde_json::json!({
        "componentCode": lcsc,
        "key": api_key,
    })
    .to_string();
    let response = ureq::post("https://open.jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/getComponentDetailByCode")
        .set("Content-Type", "application/json")
        .send_string(&body)
        .map_err(|e| Error::msg(format!("JLCPCB stock lookup failed: {e}")))?;
    let text = response
        .into_string()
        .map_err(|e| Error::msg(format!("JLCPCB stock lookup returned no body: {e}")))?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| Error::msg(format!("JLCPCB stock lookup returned bad JSON: {e}")))?;
    value
        .pointer("/data/stockCount")
        .or_else(|| value.pointer("/data/stock"))
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
        .ok_or_else(|| Error::msg("JLCPCB stock lookup had no stock field"))
}
