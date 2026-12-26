use std::{
    env::{self, consts::EXE_EXTENSION},
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::{self, Command, ExitCode, Output, Stdio},
    thread,
    time::Duration,
};

use clap::Parser;
use lustrum_daemon::{LoginStartMode, Registration};
use lustrum_protocol::{ClientError, connection::ConnectError, stop_service};
use tempfile::TempDir;

use crate::{fake, registration};

pub const CLIENT: &str = "lustrum";
pub const SERVICE: &str = "lustrumd";

/// The folder that the `lustrumd` of these tests registers itself in, instead of the real place.
const REGISTRY: &str = "TEST_REGISTRY";
const STARTS: &str = "TEST_STARTS";

/// The real `lustrum`, beside a `lustrumd` that can't find the real login start.
pub struct Installation {
    home: TempDir,
    programs: TempDir,
    registry: TempDir,
    versions: String,
}

#[derive(Parser)]
struct ServiceArguments {
    #[command(subcommand)]
    mode: Option<LoginStartMode>,
}

pub fn run_service() -> ExitCode {
    // Nothing is left behind, whatever happens to the test.
    thread::spawn(|| {
        thread::sleep(Duration::from_mins(3));
        process::exit(1);
    });
    if env::args().nth(1).is_some_and(|argument| argument == "--version") {
        fake::run();
        return ExitCode::SUCCESS;
    }
    if let Some(change) = ServiceArguments::parse().mode {
        let registry = env::var_os(REGISTRY).unwrap();
        return change.run(|_| Ok(Registration::in_folder(Path::new(&registry)).unwrap()));
    }
    let mut starts = File::options()
        .append(true)
        .create(true)
        .open(env::var_os(STARTS).unwrap())
        .unwrap();
    starts.write_all(b"start\n").unwrap();
    fake::run();
    ExitCode::SUCCESS
}

impl Installation {
    pub fn new() -> Self {
        Self::of_version(concat!(env!("CARGO_PKG_VERSION"), " 1"))
    }

    pub fn of_version(versions: &str) -> Self {
        // Files can only be linked to within one drive.
        let programs = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let installation = Self {
            home: tempfile::tempdir().unwrap(),
            registry: registration::folder(),
            programs,
            versions: versions.to_owned(),
        };
        fs::hard_link(env!("CARGO_BIN_EXE_lustrum"), installation.program(CLIENT)).unwrap();
        fs::hard_link(env::current_exe().unwrap(), installation.program(SERVICE)).unwrap();
        installation
    }

    pub fn program(&self, name: &str) -> PathBuf {
        self.programs.path().join(name).with_extension(EXE_EXTENSION)
    }

    pub fn folder(&self, name: &str) -> PathBuf {
        self.home.path().join(name)
    }

    pub fn state(&self) -> PathBuf {
        self.folder("state")
    }

    pub fn registry(&self) -> &Path {
        self.registry.path()
    }

    pub fn command(&self, command: &str) -> Command {
        let mut lustrum = Command::new(self.program(CLIENT));
        for variable in ["HOME", "USERPROFILE", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            lustrum.env(variable, self.folder("nowhere"));
        }
        lustrum
            .args(["service", command])
            .env("LUSTRUM_HOME", self.home.path())
            .env("CLAUDE_CONFIG_DIR", self.folder("claude"))
            .env(fake::VERSIONS, &self.versions)
            .env(REGISTRY, self.registry())
            .env(STARTS, self.folder("starts"))
            .stdin(Stdio::null());
        lustrum
    }

    pub fn service(&self, command: &str) -> Output {
        self.command(command).output().unwrap()
    }

    pub fn enable_with(&self, claude_folder: &Path) -> Output {
        let mut command = self.command("enable");
        command.env("CLAUDE_CONFIG_DIR", claude_folder).output().unwrap()
    }

    /// How often a service was started, whether or not it found another one.
    pub fn starts(&self) -> usize {
        fs::read_to_string(self.folder("starts"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    pub fn saved_folders(&self) -> String {
        fs::read_to_string(self.state().join("folders.toml")).unwrap()
    }

    /// What the system would read when the user logs in.
    pub fn registered(&self) -> Option<String> {
        registration::read(self.registry())
    }

    pub fn register(&self, program: &str) {
        registration::write(self.registry(), program);
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        let stopped = stop_service(&self.state());
        if !matches!(stopped, Ok(()) | Err(ClientError::Connect(ConnectError::NotRunning))) {
            eprintln!(
                "the service of {} may still run: {stopped:?}",
                self.home.path().display()
            );
        }
    }
}
