use ferrite::pcb::sexp::{self, Node};

#[test]
fn parses_nested_and_quoted() {
    let forms = sexp::parse(r#"(net 1 "GND") (gr_line (start 0 0) (end 1 1))"#).unwrap();
    assert_eq!(forms.len(), 2);
    assert_eq!(forms[0].arg_atom(0), Some("1"));
    assert_eq!(forms[0].arg_atom(1), Some("GND"));
    assert_eq!(sexp::parse(&sexp::to_string(&forms)).unwrap().len(), 2);
}

#[test]
fn truncated_input_errors_not_panics() {
    assert!(sexp::parse("(net 1 \"GND\"").is_err());
    assert!(sexp::parse("(a (b)").is_err());
    assert!(sexp::parse(")").is_err());
}

#[test]
fn find_locates_children() {
    let forms = sexp::parse("(footprint (at 1 2 90) (fp_text) (at 3 4))").unwrap();
    let ats = forms[0].find_all("at");
    assert_eq!(ats.len(), 2);
    assert_eq!(ats[0].arg_atom(0), Some("1"));
    assert!(forms[0].find("missing").is_none());
}

#[test]
fn quoted_escapes_round_trip() {
    let forms = sexp::parse(r#"(value "a \"quoted\" \\ thing")"#).unwrap();
    assert_eq!(forms[0].arg_atom(0), Some(r#"a "quoted" \ thing"#));
}

#[test]
fn atoms_preserve_spelling() {
    let forms = sexp::parse("(version 20240108)").unwrap();
    assert!(matches!(&forms[0], Node::List(items) if items.len() == 2));
    assert_eq!(forms[0].arg_atom(0), Some("20240108"));
}

#[test]
fn quoted_unicode_round_trips() {
    let forms = sexp::parse("(value \"héllo ☃\")").unwrap();
    assert_eq!(forms[0].arg_atom(0), Some("héllo ☃"));
}

#[test]
fn parses_a_large_quoted_atom_in_linear_time() {
    // A real board can carry a megabyte of quoted strings. Re-validating the
    // remaining file for every character makes export quadratic and stalls it.
    let text = format!("(value \"{}\")", "a".repeat(128 * 1024));
    let started = std::time::Instant::now();
    let forms = sexp::parse(&text).unwrap();
    let elapsed = started.elapsed();

    assert_eq!(forms[0].arg_atom(0).unwrap().len(), 128 * 1024);
    assert!(
        elapsed < std::time::Duration::from_millis(250),
        "parsing a 128 KiB quoted atom took {elapsed:?}"
    );
}

#[test]
fn quoted_atoms_keep_their_quotes() {
    // KiCad expects e.g. `(generator_version "8.0")` as a string; emitting it
    // bare makes the board unloadable.
    let text = r#"(kicad_pcb (generator_version "8.0") (paper "A4") (net 1 GND))"#;
    let out = sexp::to_string(&sexp::parse(text).unwrap());
    assert!(out.contains(r#"(generator_version "8.0")"#), "{out}");
    assert!(out.contains(r#"(paper "A4")"#), "{out}");
    assert!(out.contains("(net 1 GND)"), "{out}");
}
