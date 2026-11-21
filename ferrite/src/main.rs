use clap::Parser;

fn main() {
    if let Err(err) = ferrite::run() {
        eprintln!("error: {err:#}");
        std::process::exit(1);
    }
}

// Keep `Parser` imported for `Cli::parse` used through the lib; silence unused warnings.
#[allow(dead_code)]
fn _assert_parser<T: Parser>() {}
