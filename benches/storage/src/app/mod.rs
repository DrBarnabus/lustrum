//! Measures the desktop app with a real service on the standard dataset, from the start of the process or from a click
//! to the frame with the new numbers.

pub mod busy;
#[path = "../../../../crates/lustrum-app/examples/end_to_end/measured.rs"]
mod measured;
mod report;

use std::{
    fs,
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use clap::ValueEnum;
use jiff::Timestamp as Moment;
use lustrum_dataset::Spec;
use lustrum_model::{CLAUDE_CODE, DateRange, Source, SourceMode, SourceState};
use lustrum_protocol::{Client, stop_service};
use serde::de::DeserializeOwned;

use crate::{
    Programs,
    dataset::{self, Scratch},
    error::Error,
    home::Home,
    interruption::Interruption,
    lustrumd::{Running, configuration, connect, in_home, state_folder, stop_service_left_in},
    machine,
    output::Timings,
    queries::Workers,
    requests,
};
use measured::{Change, Launch};

const LAUNCHES: usize = 15;
const LAUNCHES_IN_A_TRIAL: usize = 2;
const TIME_BETWEEN_LAUNCHES: Duration = Duration::from_millis(500);
const TIME_BETWEEN_LOOKS: Duration = Duration::from_millis(100);
const LONGEST_WAIT: Duration = Duration::from_mins(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Windows {
    /// Without what only happens to a window that shows.
    Hidden,
    /// The windows show and take the focus.
    Visible,
}

struct Launches {
    /// The worker still runs from the launch before.
    warm: Vec<Launch>,
    /// The service has just started, and has no worker yet.
    cold: Vec<Launch>,
}

pub fn run(windows: Windows, is_trial: bool, spec: Spec) -> Result<(), Error> {
    let launches = if is_trial { LAUNCHES_IN_A_TRIAL } else { LAUNCHES };
    let consent = Consent {
        windows: 3 * launches + 2,
        minutes: if is_trial { 1 } else { 5 },
    };
    if !is_trial {
        let minutes = if windows == Windows::Visible { 6 } else { 5 };
        eprintln!("This takes about {minutes} min");
    }
    with_service(windows, SourceMode::Auto, consent, spec, |bench| {
        measure(bench, launches, is_trial, spec)
    })
}

/// What whoever sits at the computer is asked for if windows show.
struct Consent {
    windows: usize,
    minutes: u32,
}

/// Prepares a service of its own on the standard dataset, and stops whatever still runs of it in the end.
fn with_service(
    windows: Windows,
    mode: SourceMode,
    consent: Consent,
    spec: Spec,
    measure: impl FnOnce(&Bench<'_>) -> Result<(), Error>,
) -> Result<(), Error> {
    if windows == Windows::Visible && !io::stdin().is_terminal() {
        return Err(Error::Unexpected(
            "the windows only show if somebody agrees at a terminal, so run this in one",
        ));
    }
    let programs = Programs::find()?;
    // Ctrl+C still ends this at once.
    let dataset = dataset::find_or_generate(&programs.files().join("datasets"), spec)?;
    let interruption = Interruption::by_signal()?;
    let folder = programs.files().join("app");
    stop_service_left_in(&home_in(&folder))?;
    let scratch = Scratch::new(folder)?;
    eprintln!("Preparing the service");
    let measured =
        Bench::prepare(programs, scratch.path(), dataset, windows, mode, spec, &interruption).and_then(|bench| {
            if windows == Windows::Visible {
                wait_for_consent(&consent, &interruption)?;
            }
            measure(&bench)
        });
    // The service and the app are told to stop as well, so that may be noticed first.
    measured.map_err(|error| interruption.check().err().unwrap_or(error))
}

fn measure(bench: &Bench<'_>, launches: usize, is_trial: bool, spec: Spec) -> Result<(), Error> {
    eprintln!("Launches with a worker that has stopped");
    let mut cold = Vec::new();
    for _ in 0..launches {
        let service = bench.start_service()?;
        cold.push(bench.launch()?);
        bench.stop(service)?;
    }

    eprintln!("Launches with a worker that runs");
    let service = bench.start_service()?;
    bench.wait_until_settled()?;
    bench.launch()?;
    let warm = (0..launches).map(|_| bench.launch()).collect::<Result<_, _>>()?;
    let measured = Launches { warm, cold };

    eprintln!("Changes of page and filter");
    let changes = bench.changes(is_trial)?;

    println!("# Desktop app\n");
    machine::describe(&format!("{} events, seed {}", spec.events, spec.seed))?;
    match bench.windows {
        Windows::Hidden => report::hidden(&measured, &changes),
        Windows::Visible => {
            eprintln!("Launches of lustrum-app itself");
            let first_frames = (0..launches).map(|_| bench.first_frame_of_program());
            report::visible(&measured, &changes, first_frames.collect::<Result<_, _>>()?);
        }
    }
    bench.stop(service)
}

/// The folder that the service collects from, which has nothing in it at first.
fn source_in(home: &Path) -> PathBuf {
    home.join("source")
}

fn home_in(folder: &Path) -> PathBuf {
    folder.join("home")
}

/// Whoever sits at the computer has to agree.
fn wait_for_consent(Consent { windows, minutes }: &Consent, interruption: &Interruption) -> Result<(), Error> {
    eprintln!(
        "\nIn a moment, {windows} windows of Lustrum open one after another. Each takes the focus and closes by itself, for \
         about {minutes} min altogether. Please don't type, click or move the mouse until it is over.\n\n\
         Press Enter to begin, or type anything else before it to leave."
    );
    let mut line = String::new();
    let has_agreed = io::stdin().read_line(&mut line)? > 0 && line.trim().is_empty();
    // On Windows, reading goes on after Ctrl+C.
    interruption.check()?;
    has_agreed.then_some(()).ok_or(Error::Interrupted)
}

struct Bench<'a> {
    programs: Programs,
    home: PathBuf,
    state: PathBuf,
    /// The end of the dataset, which is the present for the app.
    now: String,
    windows: Windows,
    interruption: &'a Interruption,
}

impl<'a> Bench<'a> {
    /// The first start replaces the made-up prices of the dataset, and with them all costs. The worker's copy is made
    /// after that.
    fn prepare(
        programs: Programs,
        folder: &Path,
        dataset: PathBuf,
        windows: Windows,
        mode: SourceMode,
        spec: Spec,
        interruption: &'a Interruption,
    ) -> Result<Self, Error> {
        let home = Home {
            path: home_in(folder),
            dataset,
            saved: folder.join("saved"),
        };
        home.start_without_copy()?;
        let source = source_in(&home.path);
        fs::create_dir_all(source.join("projects"))?;
        let source = Source {
            name: "made-up".to_owned(),
            path: source.to_string_lossy().into_owned(),
            agent_type: CLAUDE_CODE.to_owned(),
            mode,
            state: SourceState::Offline,
        };
        fs::write(home.path.join("config.toml"), configuration(&source)?)?;

        let workers = Workers {
            folder: home.data(),
            program: programs.lustrumd(),
        };
        let bench = Self {
            programs,
            state: state_folder(&home.path)?,
            home: home.path,
            now: Moment::from_millisecond(spec.end)?
                .in_tz(requests::TIME_ZONE)?
                .to_string(),
            windows,
            interruption,
        };
        let service = bench.start_service()?;
        bench.stop(service)?;
        workers.answer(&requests::overview(DateRange::default(), spec.end))?;
        Ok(bench)
    }

    fn start_service(&self) -> Result<Running, Error> {
        let service = Running::lustrumd(&self.programs.lustrumd(), &self.home)?;
        connect(&self.home)?;
        Ok(service)
    }

    fn stop(&self, service: Running) -> Result<(), Error> {
        stop_service(&self.state)?;
        drop(service);
        Ok(())
    }

    /// Two seconds after its start, the service compares every session with its recorded total.
    fn wait_until_settled(&self) -> Result<(), Error> {
        let client = Client::connect(&self.state)?;
        let started = Instant::now();
        while client.status()?.wait()?.value.defects.is_none() {
            self.interruption.check()?;
            if started.elapsed() > LONGEST_WAIT {
                return Err(Error::Unexpected("the service is still busy after its start"));
            }
            thread::sleep(TIME_BETWEEN_LOOKS);
        }
        Ok(())
    }

    fn launch(&self) -> Result<Launch, Error> {
        self.pause()?;
        let mut command = self.end_to_end("launch");
        let started_at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        command.arg(started_at.as_micros().to_string());
        if self.windows == Windows::Visible {
            command.arg("--visible");
        }
        printed_by(&mut command)
    }

    fn pause(&self) -> Result<(), Error> {
        thread::sleep(TIME_BETWEEN_LAUNCHES);
        self.interruption.check()
    }

    fn changes(&self, is_trial: bool) -> Result<Vec<Change>, Error> {
        let mut command = self.end_to_end("changes");
        command.args(is_trial.then_some("--trial"));
        command.args((self.windows == Windows::Visible).then_some("--visible"));
        printed_by(&mut command)
    }

    fn end_to_end(&self, mode: &str) -> Command {
        let program = self.programs.program("examples/end_to_end");
        let mut command = in_home(&program, &self.home);
        command.args([&self.now, mode]);
        command
    }

    /// Until the app as users have it says that its first frame was there, which has no numbers yet.
    fn first_frame_of_program(&self) -> Result<Duration, Error> {
        self.pause()?;
        let started = Instant::now();
        let app = Running::until_it_logs(
            "first frame presented",
            &self.programs.program("lustrum-app"),
            &self.home,
        )?;
        let elapsed = started.elapsed();
        drop(app);
        Ok(elapsed)
    }
}

fn printed_by<T: DeserializeOwned>(command: &mut Command) -> Result<T, Error> {
    let output = command.stdin(Stdio::null()).stderr(Stdio::inherit()).output()?;
    if !output.status.success() {
        return Err(Error::Unexpected("the app could not be measured"));
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn times_of<T>(measured: &[T], time: impl Fn(&T) -> Duration) -> Timings {
    measured.iter().map(time).collect()
}
