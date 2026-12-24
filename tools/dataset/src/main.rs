use std::{error::Error as _, path::PathBuf, process::ExitCode, time::Instant};

use clap::Parser;
use lustrum_dataset::{DEFAULT_END, DEFAULT_EVENTS, Spec};

/// Writes a synthetic dataset into a new Lustrum database.
#[derive(Parser)]
struct Arguments {
    /// The database to create. It must not exist.
    output: PathBuf,
    #[arg(long)]
    seed: u64,
    /// Messages and tool calls together.
    #[arg(long, default_value_t = DEFAULT_EVENTS)]
    events: u64,
    /// The moment the dataset ends, in milliseconds since the Unix epoch.
    #[arg(long, default_value_t = DEFAULT_END)]
    end: i64,
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let spec = Spec {
        seed: arguments.seed,
        events: arguments.events,
        end: arguments.end,
    };
    let started = Instant::now();
    match lustrum_dataset::write(&arguments.output, spec) {
        Ok(summary) => {
            println!("{summary}");
            println!("written in {:.1} s", started.elapsed().as_secs_f64());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            let mut cause = error.source();
            while let Some(error) = cause {
                eprintln!("  caused by: {error}");
                cause = error.source();
            }
            ExitCode::FAILURE
        }
    }
}
