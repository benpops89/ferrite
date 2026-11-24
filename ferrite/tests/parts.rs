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
    assert_eq!(esp32.value, "ESP32-WROOM-32D-N4");
    assert_eq!(esp32.package, "ESP32-WROOM-32D");
    assert!(!esp32.basic, "modules are Extended parts at JLCPCB");
}

#[test]
fn searches_fixture_csv() {
    let hits = search(cache(), "ESP32").unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].lcsc, "C701341");
    assert!(!hits[0].basic, "the ESP32 module is an Extended part");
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

#[test]
fn reads_the_real_catalogue_header() {
    // The published CSV names its columns lcsc/mfr/package/stock/basic, with
    // `basic` as 0 or 1. If we only understand a made-up header, every part
    // looks Extended and `--basic-only` returns nothing.
    let all = ferrite::parts::load_all(cache()).unwrap();

    let resistor = all.iter().find(|p| p.lcsc == "C25744").unwrap();
    assert_eq!(resistor.value, "0402WGF1002TCE", "value comes from the mfr column");
    assert_eq!(resistor.package, "0402");
    assert_eq!(resistor.stock, Some(21489602));
    assert!(resistor.basic, "basic=1 must parse as a basic part");

    let esp32 = all.iter().find(|p| p.lcsc == "C701341").unwrap();
    assert!(!esp32.basic, "basic=0 must not parse as basic");
}

#[test]
fn basic_only_actually_filters_the_real_catalogue() {
    let basic = search_filtered(cache(), "0402", true).unwrap();
    assert_eq!(basic.len(), 3, "three 0402 parts are basic");
    let all = search_filtered(cache(), "0402", false).unwrap();
    assert_eq!(all.len(), 3);

    // The ESP32 is Extended and must be excluded by the basic-only filter.
    assert!(search_filtered(cache(), "ESP32", true).unwrap().is_empty());
}

#[test]
fn quoted_description_commas_do_not_shift_columns() {
    let all = ferrite::parts::load_all(cache()).unwrap();
    let esp32 = all.iter().find(|p| p.lcsc == "C701341").unwrap();
    // Its description contains a comma inside quotes, before the stock column.
    assert_eq!(esp32.stock, Some(4820));
}

#[test]
fn lcsc_numbers_are_normalised_with_the_c_prefix() {
    // The published CSV stores bare digits ("307331"); every other surface
    // (parts.json, JLCPCB, users) writes "C307331".
    let all = ferrite::parts::load_all(cache()).unwrap();
    assert!(all.iter().all(|p| p.lcsc.starts_with('C')), "lcsc must carry the C prefix");
    assert!(all.iter().any(|p| p.lcsc == "C701341"));
}

#[test]
fn lookup_accepts_the_bare_digit_form() {
    let with_prefix = ferrite::parts::stock(cache(), "C701341").unwrap();
    let bare = ferrite::parts::stock(cache(), "701341").unwrap();
    assert_eq!(with_prefix.lcsc, bare.lcsc);
    assert_eq!(bare.lcsc, "C701341");
    assert_eq!(bare.snapshot_stock, Some(4820));
}

#[test]
fn macropad_passives_are_in_the_bin() {
    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    for (name, lcsc) in [
        ("res-0603-27r", "C25190"),
        ("res-0402-5k1", "C25905"),
        ("res-0402-1k", "C11702"),
        ("cap-0402-1u", "C52923"),
        ("cap-0402-33p", "C1562"),
    ] {
        let p = bin.get(name).unwrap_or_else(|| panic!("missing {name}"));
        assert_eq!(p.lcsc, lcsc);
        assert!(!p.value.is_empty() && !p.package.is_empty());
    }
}

#[test]
fn hotswap_socket_pads_are_on_the_back() {
    use ferrite::pcb::sexp::Node;
    let bin = ferrite::parts_bin::load_bin(Path::new("parts")).unwrap();
    let part = bin.get("hotswap-kailh-mx").unwrap();
    let pads = part.footprint.find_all("pad");
    let numbered: Vec<_> = pads
        .iter()
        .filter(|p| !p.arg_atom(0).unwrap_or("").is_empty())
        .collect();
    assert_eq!(numbered.len(), 2);
    for pad in numbered {
        let layers: String = pad
            .find("layers")
            .unwrap()
            .args()
            .iter()
            .filter_map(Node::atom)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            layers.contains("B.Cu"),
            "pad {} not on B.Cu: {layers}",
            pad.arg_atom(0).unwrap()
        );
    }
    assert!(pads.iter().any(|p| p.arg_atom(1) == Some("np_thru_hole")));
}
