#![windows_subsystem = "windows"]

#[cfg(windows)]
use std::{
    env, io,
    path::{Path, PathBuf},
};
use std::{process::ExitCode, time::Instant};

use clap::Parser;
use lustrum_terminal::ParentTerminal;

/// Shows what your Claude Code sessions did and cost.
#[derive(Parser)]
#[command(name = "lustrum-app", version)]
struct Arguments {
    /// Writes a shortcut to this program, and ends.
    #[cfg(windows)]
    #[arg(long, hide = true, value_name = "FILE")]
    write_shortcut: Option<PathBuf>,
}

fn main() -> ExitCode {
    let started_at = Instant::now();
    let terminal = ParentTerminal::attach();
    #[cfg_attr(not(windows), expect(unused_variables, reason = "only Windows has an argument"))]
    let arguments = Arguments::parse();
    #[cfg(windows)]
    if let Some(shortcut) = arguments.write_shortcut {
        return match write_shortcut(&shortcut) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("{} can't be written: {error}", shortcut.display());
                ExitCode::FAILURE
            }
        };
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        // They are reported on standard error, with a panic if it can't be written to.
        .log_internal_errors(false)
        .init();
    lustrum_app::run(started_at, terminal);
    ExitCode::SUCCESS
}

#[cfg(windows)]
fn write_shortcut(shortcut: &Path) -> io::Result<()> {
    lustrum_app::shortcut::write(shortcut, &env::current_exe()?)
}
