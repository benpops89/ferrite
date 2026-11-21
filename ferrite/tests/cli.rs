#[test]
fn version_and_help_work() {
    let bin = env!("CARGO_BIN_EXE_ferrite");
    assert!(std::process::Command::new(bin)
        .arg("--version")
        .output()
        .unwrap()
        .status
        .success());
    assert!(std::process::Command::new(bin)
        .arg("--help")
        .output()
        .unwrap()
        .status
        .success());
}

#[test]
fn all_subcommands_are_exposed() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ferrite"))
        .arg("--help")
        .output()
        .unwrap();
    let help = String::from_utf8_lossy(&out.stdout);
    for cmd in [
        "new",
        "place",
        "route",
        "gate",
        "export",
        "parts",
        "skills",
        "export-dataset",
    ] {
        assert!(help.contains(cmd), "missing subcommand `{cmd}` in help");
    }
}
