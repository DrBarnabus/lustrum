#![windows_subsystem = "windows"]

use std::time::Instant;

use clap::Parser;
use lustrum_terminal::ParentTerminal;

/// Shows what your Claude Code sessions did and cost.
#[derive(Parser)]
#[command(name = "lustrum-app", version)]
struct Arguments {}

fn main() {
    let started_at = Instant::now();
    let terminal = ParentTerminal::attach();
    Arguments::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        // They are reported on standard error, with a panic if it can't be written to.
        .log_internal_errors(false)
        .init();
    lustrum_app::run(started_at, terminal);
}
