use std::{
    env::{self, consts::EXE_EXTENSION},
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{self, Command, ExitCode, Output, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

use clap::{Parser, Subcommand};
use lustrum_daemon::{
    Claim, Config, Daemon, Environment, FolderError, Inbox, Limits, LoginStartMode, Registration, WorkerMode,
    set_up_process,
};
use lustrum_protocol::{ALREADY_RUNNING, ClientError, connection::ConnectError, stop_service};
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
    pub proxy: DeadEnd,
}

/// Stands where the proxy would, and keeps each request waiting until it is hung up on.
pub struct DeadEnd {
    address: String,
    pub requests: Receiver<(String, TcpStream)>,
}

impl DeadEnd {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (asked, requests) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                if asked.send((line, stream)).is_err() {
                    break;
                }
            }
        });
        Self { address, requests }
    }
}

#[derive(Parser)]
struct ServiceArguments {
    #[command(subcommand)]
    mode: Option<ServiceMode>,
}

#[derive(Subcommand)]
enum ServiceMode {
    #[command(flatten)]
    Worker(WorkerMode),
    #[command(flatten)]
    LoginStart(LoginStartMode),
}

pub fn run_service() -> ExitCode {
    // Nothing is left behind, whatever happens to the test.
    thread::spawn(|| {
        thread::sleep(Duration::from_mins(3));
        process::exit(1);
    });
    let is_fake = env::var_os(fake::VERSIONS).is_some();
    if env::args().nth(1).is_some_and(|argument| argument == "--version") {
        if is_fake {
            fake::run();
        } else {
            println!("lustrumd {}", env!("CARGO_PKG_VERSION"));
        }
        return ExitCode::SUCCESS;
    }
    match ServiceArguments::parse().mode {
        Some(ServiceMode::Worker(worker)) => {
            return worker.run().map_or(ExitCode::FAILURE, |()| ExitCode::SUCCESS);
        }
        Some(ServiceMode::LoginStart(change)) => {
            let registry = env::var_os(REGISTRY).unwrap();
            return change.run(|_| Ok(Registration::in_folder(Path::new(&registry)).unwrap()));
        }
        None => {}
    }
    let mut starts = File::options()
        .append(true)
        .create(true)
        .open(env::var_os(STARTS).unwrap())
        .unwrap();
    starts.write_all(b"start\n").unwrap();
    if is_fake {
        fake::run();
    } else {
        collect();
    }
    ExitCode::SUCCESS
}

/// What `lustrumd` does, apart from logging to files.
fn collect() {
    set_up_process();
    let inbox = Inbox::default();
    let claim = match Claim::take(&Environment::read().unwrap()) {
        Ok(claim) => claim,
        Err(FolderError::AlreadyRunning) => process::exit(ALREADY_RUNNING.into()),
        Err(error) => panic!("{error}"),
    };
    let folders = &claim.folders;
    let config = Config::read(&folders.config_file(), &folders.default_source).unwrap();
    let mut daemon = Daemon::start(claim, env::current_exe().unwrap(), Limits::default()).unwrap();
    daemon.listen(&config, &inbox).unwrap();
    daemon.collect(&config, inbox).unwrap();
}

impl Installation {
    pub fn new() -> Self {
        Self::of_version(concat!(env!("CARGO_PKG_VERSION"), " 6"))
    }

    /// With a `lustrumd` that collects, rather than one that only says hello and stops.
    pub fn collecting() -> Self {
        Self::of_version("")
    }

    pub fn of_version(versions: &str) -> Self {
        // Files can only be linked to within one drive.
        let programs = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let installation = Self {
            home: tempfile::tempdir().unwrap(),
            registry: registration::folder(),
            programs,
            versions: versions.to_owned(),
            proxy: DeadEnd::new(),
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
        self.lustrum(&["service", command])
    }

    pub fn lustrum(&self, arguments: &[&str]) -> Command {
        let mut lustrum = Command::new(self.program(CLIENT));
        for variable in ["HOME", "USERPROFILE", "XDG_CONFIG_HOME", "XDG_DATA_HOME"] {
            lustrum.env(variable, self.folder("nowhere"));
        }
        // No test may use the network, and whichever command starts the service passes its proxy on. The download takes
        // these before any proxy of the system, and `NO_PROXY`, even empty, keeps the system's exceptions out.
        for variable in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"] {
            lustrum.env(variable, &self.proxy.address);
            lustrum.env(variable.to_lowercase(), &self.proxy.address);
        }
        lustrum.env("NO_PROXY", "").env("no_proxy", "");
        lustrum
            .args(arguments)
            .env_remove("LUSTRUM_LOG")
            // That of an agent which runs the tests.
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env("LUSTRUM_HOME", self.home.path())
            .env("CLAUDE_CONFIG_DIR", self.folder("claude"))
            .env(REGISTRY, self.registry())
            .env(STARTS, self.folder("starts"))
            .stdin(Stdio::null());
        if self.versions.is_empty() {
            lustrum.env_remove(fake::VERSIONS);
        } else {
            lustrum.env(fake::VERSIONS, &self.versions);
        }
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
