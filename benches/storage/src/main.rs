//! Measures the storage from end to end on the standard dataset, and prints what it finds as Markdown.

mod dataset;
mod error;
mod events;
mod home;
mod import;
mod live;
mod lustrumd;
mod machine;
mod memory;
mod output;
mod phases;
mod profile;
mod queries;
mod requests;

use std::{env, error::Error as _, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use lustrum_daemon::DataFolder;
use lustrum_dataset::{DEFAULT_EVENTS, Spec};
use lustrum_model::Timestamp;

use dataset::Scratch;
use error::Error;
use events::EventsByDay;
use home::Home;
use memory::MEMORY_COLUMNS;
use output::print_table;
use queries::Workers;

/// Thursday 31 December 2026 at 18:00 in UTC, when most of the day's work is done.
const END: Timestamp = 1_798_740_000_000;

/// Measures Lustrum's storage on the standard dataset, and prints Markdown.
#[derive(Parser)]
struct Arguments {
    #[command(subcommand)]
    mode: Option<Mode>,
    /// How often to time each request for a few days with the worker running. It is a quarter of that for all time, and
    /// if the worker is stopped or the copy rebuilt.
    #[arg(long, default_value_t = 8)]
    samples: usize,
    #[arg(long, default_value_t = 1)]
    seed: u64,
    /// Messages and tool calls in the dataset, together.
    #[arg(long, default_value_t = DEFAULT_EVENTS)]
    events: u64,
}

#[derive(Subcommand)]
enum Mode {
    #[command(name = profile::MODE, hide = true)]
    Profile { data_folder: PathBuf },
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let result = match arguments.mode {
        Some(Mode::Profile { data_folder }) => profile::answer_with_profiles(&DataFolder::new(data_folder)),
        None => {
            let spec = Spec {
                seed: arguments.seed,
                events: arguments.events,
                end: END,
            };
            run(spec, arguments.samples.max(1))
        }
    };
    let Err(error) = result else {
        return ExitCode::SUCCESS;
    };
    eprintln!("error: {error}");
    let mut cause = error.source();
    while let Some(error) = cause {
        eprintln!("  caused by: {error}");
        cause = error.source();
    }
    ExitCode::FAILURE
}

fn run(spec: Spec, samples: usize) -> Result<(), Error> {
    let programs = env::current_exe()?;
    let programs = programs
        .parent()
        .ok_or(Error::Unexpected("this program has no folder"))?;
    let target = programs
        .parent()
        .ok_or(Error::Unexpected("this program isn't in a build folder"))?;
    let lustrumd = programs.join("lustrumd").with_extension(env::consts::EXE_EXTENSION);
    let files = target.join("benches").join("storage");
    let dataset = dataset::find_or_generate(&files.join("datasets"), spec)?;

    println!("# Storage benchmarks\n");
    machine::describe(&format!("{} events, seed {}", spec.events, spec.seed))?;
    let scratch = Scratch::new(files.join("scratch"))?;
    let home = Home {
        path: scratch.path().join("home"),
        dataset,
        saved: scratch.path().join("saved"),
    };
    let workers = Workers {
        folder: home.data(),
        program: lustrumd.clone(),
    };
    let everything = phases::prepare(&home, &workers, spec)?;
    let events = EventsByDay::count(&home.data().database())?;
    let questions = requests::questions(spec.end, &events, &everything)?;

    let times = phases::running(&home, &workers, spec, samples, &questions)?;
    phases::stopped(&home, &workers, spec, samples, &questions)?;
    phases::rebuilding(&home, &workers, spec, samples)?;

    home.start()?;
    println!("## Where the time goes\n");
    println!(
        "DuckDB's own profiles of the slowest request of each range, without anything to catch up on. The whole \
         profiles are in `benches/storage/profiles` in the build folder.\n"
    );
    for question in phases::slowest_of_each_range(&questions, &times) {
        profile::print(&home.data(), &files.join("profiles"), question)?;
    }

    println!("## Idle memory\n");
    println!("`lustrumd` on this dataset, 5 s after it was ready, with no worker started. In MiB.\n");
    let memory = memory::of_idle_lustrumd(&lustrumd, &home.path)?;
    print_table(0, &MEMORY_COLUMNS, [memory.cells().to_vec()]);

    import::run(&scratch.path().join("import"), spec, samples)
}
