use std::path::Path;

use ferrite::parts::{refresh_to, search, search_filtered, JlcPart};

fn cache() -> &'static Path {
    Path::new("tests/fixtures/basic_parts.csv")
}

#[test]
fn parses_the_catalog() {
    let all = ferrite::parts::load_all(cache()).unwrap();
    assert_eq!(all.len(), 6);
    let esp32 = all.iter().find(|p| p.lcsc == "C701341").unwrap();
    assert_eq!(esp32.value, "ESP32-WROOM-32D");
    assert_eq!(esp32.package, "ESP32-WROOM-32D");
    assert!(esp32.basic);
}

#[test]
fn searches_fixture_csv() {
    let hits = search(cache(), "ESP32").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].lcsc, "C701341");
    assert!(hits[0].basic);
}

#[test]
fn search_is_case_insensitive_across_fields() {
    assert_eq!(search(cache(), "esp32").unwrap().len(), 1);
    assert_eq!(search(cache(), "C25744").unwrap().len(), 1);
    assert_eq!(search(cache(), "0402").unwrap().len(), 3);
}

#[test]
fn basic_only_filter() {
    let all_0402 = search(cache(), "0402").unwrap();
    let basic_0402 = search_filtered(cache(), "0402", true).unwrap();
    assert_eq!(all_0402.len(), 3);
    // All three 0402 parts in the fixture are Basic, so the filter keeps them.
    assert_eq!(basic_0402.len(), 3);

    let usb_basic = search_filtered(cache(), "USB", true).unwrap();
    assert!(usb_basic.is_empty(), "USB-C is Extended in the fixture");
}

#[test]
fn no_hits_is_an_empty_vec_not_an_error() {
    assert!(search(cache(), "nonexistent-part-xyz").unwrap().is_empty());
}

#[test]
fn missing_catalog_is_an_actionable_error() {
    let err = search(Path::new("tests/fixtures/no-such.csv"), "x")
        .unwrap_err()
        .to_string();
    assert!(err.contains("ferrite parts refresh"), "got: {err}");
}

#[test]
fn refresh_to_a_missing_source_leaves_the_cache_intact() {
    let dir = std::env::temp_dir().join(format!("ferrite-parts-refresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("parts.csv");
    std::fs::write(&target, "LCSC\nC1\n").unwrap();

    // A source that cannot be read must not truncate or replace the cache.
    let result = refresh_to(Path::new("/nonexistent/source.csv"), &target);
    assert!(result.is_err());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "LCSC\nC1\n");
}

#[test]
fn part_display_is_stable() {
    let p = JlcPart {
        lcsc: "C25744".into(),
        value: "10k".into(),
        package: "0402".into(),
        basic: true,
        stock: Some(1200000),
    };
    assert_eq!(p.basic_label(), "Basic");
    assert_eq!(p.label(), "C25744  10k  0402  Basic");
}
