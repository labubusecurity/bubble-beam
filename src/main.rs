//! Thin binary wrapper: collect arguments, run, and exit with the code.

/// Entry point: delegates to the library and exits with its code.
fn main() {
    std::process::exit(bubblebeam::run_cli(std::env::args().skip(1).collect()));
}
