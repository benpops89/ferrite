use std::path::PathBuf;

#[test]
fn parts_search_reads_a_cached_catalog() {
    let dir = std::env::temp_dir().join(format!("ferrite-cli-parts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Seed the user cache by pointing XDG_CACHE_HOME at a temp directory.
    let cache_dir = dir.join("cache").join("ferrite");
    std::fs::create_dir_all(&cache_dir).unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/basic_parts.csv");
    std::fs::copy(&fixture, cache_dir.join("jlcpcb-parts.csv")).unwrap();

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .args(["parts", "search", "ESP32", "--json"])
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .output()
        .unwrap();
    assert!(result.status.success(), "stderr: {}", String::from_utf8_lossy(&result.stderr));

    let hits: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["lcsc"], "C701341");
}
