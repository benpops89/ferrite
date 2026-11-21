use std::path::Path;

use ferrite::parts::{stock, stock_with_key, JlcPart, StockReport};

fn cache() -> &'static Path {
    Path::new("tests/fixtures/basic_parts.csv")
}

#[test]
fn stock_falls_back_to_local_without_key() {
    let report = stock(cache(), "C701341").unwrap();
    assert_eq!(report.lcsc, "C701341");
    assert_eq!(report.source, "local-db");
    assert_eq!(report.assembly_stock, None, "a snapshot cannot report live assembly stock");
    assert_eq!(report.snapshot_stock, Some(4820));
}

#[test]
fn stock_is_labeled_with_its_pool() {
    let report = stock(cache(), "C25744").unwrap();
    // The catalog row is JLCPCB's view, not LCSC retail; say so explicitly.
    assert_eq!(report.pool, "jlcpcb-assembly");
    assert!(report.summary().contains("assembly"));
}

#[test]
fn unknown_part_is_an_error() {
    let err = stock(cache(), "C0000000").unwrap_err().to_string();
    assert!(err.contains("C0000000"), "got: {err}");
}

#[test]
fn no_key_means_no_network_call() {
    // Passing an empty key must behave exactly like having none.
    let report = stock_with_key(cache(), "C2286", Some("")).unwrap();
    assert_eq!(report.source, "local-db");
}

#[test]
fn stock_report_serializes_with_both_pools() {
    let report = StockReport {
        lcsc: "C1".into(),
        assembly_stock: Some(10),
        retail_stock: Some(20),
        snapshot_stock: Some(30),
        source: "live-api".into(),
        pool: "jlcpcb-assembly".into(),
    };
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["assembly_stock"], 10);
    assert_eq!(json["retail_stock"], 20);
    assert_eq!(json["source"], "live-api");
}

#[test]
fn part_rows_carry_stock_from_the_catalog() {
    let all = ferrite::parts::load_all(cache()).unwrap();
    let esp32: &JlcPart = all.iter().find(|p| p.lcsc == "C701341").unwrap();
    assert_eq!(esp32.stock, Some(4820));
}
