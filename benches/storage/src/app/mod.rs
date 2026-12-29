//! Measures the desktop app with a real service on the standard dataset, from the start of the process or from a click
//! to the frame with the new numbers.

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
use lustrum_protocol::{Client, ClientError, connection::ConnectError, stop_service};
use serde::de::DeserializeOwned;

use crate::{
    Programs,
    dataset::{self, Scratch},
    error::Error,
    home::Home,
    interruption::Interruption,
    lustrumd::{Running, configuration, in_home},
    machine,
    output::Timings,
    queries::Workers,
    requests,
};
use measured::{Change, Launch};

const LAUNCHES: usize = 15;
const TIME_BETWEEN_LAUNCHES: Duration = Duration::from_millis(500);
const TIME_BETWEEN_LOOKS: Duration = Duration::from_millis(100);
const LONGEST_WAIT: Duration = Duration::from_mins(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Windows {
    /// Launches and changes, without what only happens to a window that shows.
    Hidden,
    /// Launches only. Their windows show and take the focus.
    Visible,
}

struct Launches {
    /// The worker still runs from the launch before.
    warm: Vec<Launch>,
    /// The service has just started, and has no worker yet.
    cold: Vec<Launch>,
}

pub fn run(windows: Windows, spec: Spec) -> Result<(), Error> {
    if windows == Windows::Visible && !io::stdin().is_terminal() {
        return Err(Error::Unexpected(
            "the windows only show if somebody agrees at a terminal, so run this in one",
        ));
    }
    let programs = Programs::find()?;
    // Ctrl+C still ends this at once.
    let dataset = dataset::find_or_generate(&programs.files().join("datasets"), spec)?;
    let interruption = Interruption::by_signal()?;
    // The service and the app are told to stop as well, so that may be noticed first.
    let measured = measure(programs, dataset, windows, spec, &interruption);
    measured.map_err(|error| interruption.check().err().unwrap_or(error))
}

fn measure(
    programs: Programs,
    dataset: PathBuf,
    windows: Windows,
    spec: Spec,
    interruption: &Interruption,
) -> Result<(), Error> {
    let folder = programs.files().join("app");
    stop_service_left_in(&folder)?;
    let scratch = Scratch::new(folder)?;
    eprintln!("Preparing the service");
    let bench = Bench::prepare(programs, scratch.path(), dataset, windows, spec, interruption)?;
    if windows == Windows::Visible {
        wait_for_consent(interruption)?;
    }

    eprintln!("Launches with a worker that has stopped");
    let mut cold = Vec::new();
    for _ in 0..LAUNCHES {
        let service = bench.start_service()?;
        cold.push(bench.launch()?);
        bench.stop(service)?;
    }

    eprintln!("Launches with a worker that runs");
    let service = bench.start_service()?;
    bench.wait_until_settled()?;
    bench.launch()?;
    let warm = (0..LAUNCHES).map(|_| bench.launch()).collect::<Result<_, _>>()?;
    let launches = Launches { warm, cold };

    println!("# Desktop app\n");
    machine::describe(&format!("{} events, seed {}", spec.events, spec.seed))?;
    match windows {
        Windows::Hidden => {
            eprintln!("Changes of page and filter");
            report::hidden(&launches, &bench.changes()?);
        }
        Windows::Visible => {
            eprintln!("Launches of lustrum-app itself");
            let first_frames = (0..LAUNCHES).map(|_| bench.first_frame_of_program());
            report::visible(&launches, first_frames.collect::<Result<_, _>>()?);
        }
    }
    bench.stop(service)
}

/// By a run that was killed. It would hold on to the folder.
fn stop_service_left_in(folder: &Path) -> Result<(), Error> {
    match stop_service(&state_folder(&home_in(folder))?) {
        Err(ClientError::Connect(ConnectError::NotRunning)) => Ok(()),
        stopped => Ok(stopped?),
    }
}

fn home_in(folder: &Path) -> PathBuf {
    folder.join("home")
}

fn state_folder(home: &Path) -> Result<PathBuf, Error> {
    let home = lustrum_protocol::Home {
        lustrum: Some(home.to_owned()),
        user: None,
    };
    let folder = home.state_folder();
    folder.map_err(|_| Error::Unexpected("the service has no state folder"))
}

/// Whoever sits at the computer has to agree.
fn wait_for_consent(interruption: &Interruption) -> Result<(), Error> {
    eprintln!(
        "\nIn a moment, {} windows of Lustrum open one after another. Each takes the focus and closes by itself, for \
         about a minute altogether. Please don't type or click until it is over.\n\n\
         Press Enter to begin, or type anything else before it to leave.",
        3 * LAUNCHES + 1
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
        spec: Spec,
        interruption: &'a Interruption,
    ) -> Result<Self, Error> {
        let home = Home {
            path: home_in(folder),
            dataset,
            saved: folder.join("saved"),
        };
        home.start_without_copy()?;
        let source = home.path.join("source");
        fs::create_dir_all(source.join("projects"))?;
        let source = Source {
            name: "nothing".to_owned(),
            path: source.to_string_lossy().into_owned(),
            agent_type: CLAUDE_CODE.to_owned(),
            mode: SourceMode::Auto,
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

    /// Fails if the service would collect anything but the empty source.
    fn start_service(&self) -> Result<Running, Error> {
        let service = Running::lustrumd(&self.programs.lustrumd(), &self.home)?;
        let status = Client::connect(&self.state)?.status()?.wait()?.value;
        let is_own = |path: &str| Path::new(path).starts_with(&self.home);
        if status.sources.is_empty() || !status.sources.iter().all(|source| is_own(&source.path)) {
            return Err(Error::Unexpected("the service has other sources than it was given"));
        }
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

    fn changes(&self) -> Result<Vec<Change>, Error> {
        printed_by(&mut self.end_to_end("changes"))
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
