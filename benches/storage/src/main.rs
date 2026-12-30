//! Measures the storage from end to end on the standard dataset, the desktop app on the same, the first import of a real
//! Claude Code folder, or how soon a client hears of running sessions, and prints what it finds as Markdown.

mod app;
mod dataset;
mod error;
mod events;
mod first_import;
#[allow(dead_code)]
#[path = "../../../crates/lustrum-collect/src/claude_code/tests/fixtures.rs"]
mod fixtures;
mod home;
mod ids;
mod import;
mod interruption;
mod live;
mod lustrumd;
mod machine;
mod memory;
mod output;
mod phases;
mod profile;
mod queries;
mod requests;
mod running;

use std::{env, path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use lustrum_daemon::DataFolder;
use lustrum_dataset::{DEFAULT_EVENTS, Spec};
use lustrum_model::Timestamp;

use app::Windows;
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
    /// Measures the first import of a real Claude Code folder instead, and prints Markdown.
    FirstImport {
        #[arg(long, default_value_t = 5)]
        samples: usize,
        /// `CLAUDE_CONFIG_DIR` or `~/.claude` if it isn't given.
        #[arg(long)]
        folder: Option<PathBuf>,
    },
    /// Measures how long the desktop app takes to start, and to change its page or filter, and prints Markdown.
    App {
        #[arg(value_enum, default_value_t = Windows::Hidden)]
        windows: Windows,
        /// With hardly any samples, to see whether everything works. The numbers say nothing.
        #[arg(long)]
        trial: bool,
    },
    /// Measures the desktop app while ten made-up sessions are busy: how soon an event is on its pages, and the
    /// processor time of everything that runs. Prints Markdown.
    Busy {
        #[arg(value_enum, default_value_t = Windows::Hidden)]
        windows: Windows,
        /// Follows only Live, with a source that is polled.
        #[arg(long)]
        polled: bool,
        /// Everything only for some seconds, to see whether it works. The numbers say nothing.
        #[arg(long)]
        trial: bool,
        /// How many tool calls each session has before that.
        #[arg(long, default_value_t = 2_000)]
        calls: u32,
    },
    /// Measures how soon a client hears of what happens in ten busy sessions instead, which are made up, and prints
    /// Markdown.
    RunningSessions {
        /// For how long the sessions go on, each with a new record a second.
        #[arg(long, default_value_t = 60)]
        seconds: u32,
        /// How many tool calls each session has before that.
        #[arg(long, default_value_t = 2_000)]
        calls: u32,
    },
    #[command(name = running::HOLD_MODE, hide = true)]
    HoldSession,
    #[command(name = profile::MODE, hide = true)]
    Profile { data_folder: PathBuf },
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let spec = Spec {
        seed: arguments.seed,
        events: arguments.events,
        end: END,
    };
    let result = match arguments.mode {
        Some(Mode::Profile { data_folder }) => profile::answer_with_profiles(&DataFolder::new(data_folder)),
        Some(Mode::FirstImport { samples, folder }) => {
            Programs::find().and_then(|programs| first_import::run(&programs, folder.as_deref(), samples.max(1)))
        }
        Some(Mode::App { windows, trial }) => app::run(windows, trial, spec),
        Some(Mode::Busy {
            windows,
            polled,
            trial,
            calls,
        }) => app::busy::run(windows, polled, trial, calls, spec),
        Some(Mode::RunningSessions { seconds, calls }) => {
            Programs::find().and_then(|programs| running::run(&programs, seconds.max(2), calls))
        }
        Some(Mode::HoldSession) => running::hold_session(),
        None => run(spec, arguments.samples.max(1)),
    };
    let Err(error) = result else {
        return ExitCode::SUCCESS;
    };
    eprintln!("error: {}", error.messages().join("\n  caused by: "));
    ExitCode::FAILURE
}

/// The folder in the build folder that holds this program and `lustrumd`.
struct Programs(PathBuf);

impl Programs {
    fn find() -> Result<Self, Error> {
        let program = env::current_exe()?;
        let folder = program
            .parent()
            .ok_or(Error::Unexpected("this program has no folder"))?;
        Ok(Self(folder.to_owned()))
    }

    fn lustrumd(&self) -> PathBuf {
        self.program("lustrumd")
    }

    fn program(&self, name: &str) -> PathBuf {
        self.0.join(name).with_extension(env::consts::EXE_EXTENSION)
    }

    /// Where the benchmarks keep their own files.
    fn files(&self) -> PathBuf {
        self.0.with_file_name("benches").join("storage")
    }
}

fn run(spec: Spec, samples: usize) -> Result<(), Error> {
    let programs = Programs::find()?;
    let lustrumd = programs.lustrumd();
    let files = programs.files();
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
    ids::print(&home, &scratch.path().join("ids"))?;
    phases::without_a_pause(&home, &workers, spec, &questions)?;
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
