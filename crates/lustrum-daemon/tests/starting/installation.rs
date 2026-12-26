use std::{
    borrow::BorrowMut,
    env::{self, consts::EXE_EXTENSION},
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Output, Stdio},
    sync::{
        Mutex,
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use lustrum_protocol::connection::Stream;
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};
use tempfile::TempDir;

use crate::{
    fake::VERSIONS,
    support::{Home, WORKER_PROGRAM, eventually, isolated, kill, with_process},
};

pub const CLIENT: &str = "client";
pub const SERVICE: &str = "lustrumd";

/// So long that only something that hangs takes longer.
const PATIENCE: Duration = Duration::from_secs(60);

/// A folder with a client and a `lustrumd`, and a home for them. Whatever still runs for that home is ended with it.
pub struct Installation {
    pub home: Home,
    programs: TempDir,
    fake_versions: Option<&'static str>,
    shared_home: Option<PathBuf>,
}

impl Installation {
    pub fn new() -> Self {
        Self::with(PathBuf::from(WORKER_PROGRAM), None)
    }

    pub fn of_fake(versions: &'static str) -> Self {
        Self::with(env::current_exe().unwrap(), Some(versions))
    }

    fn with(service: PathBuf, fake_versions: Option<&'static str>) -> Self {
        let installation = Self {
            home: Home::new(),
            // Files can only be linked to within one drive.
            programs: tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap(),
            fake_versions,
            shared_home: None,
        };
        fs::hard_link(env::current_exe().unwrap(), installation.program(CLIENT)).unwrap();
        fs::hard_link(service, installation.program(SERVICE)).unwrap();
        installation
    }

    pub fn with_home_of(mut self, other: &Self) -> Self {
        self.shared_home = Some(other.home_folder());
        self
    }

    fn home_folder(&self) -> PathBuf {
        self.shared_home.clone().unwrap_or_else(|| self.home.path())
    }

    pub fn program(&self, name: &str) -> PathBuf {
        let path = self.programs.path().join(name);
        if name.contains('.') {
            path
        } else {
            path.with_extension(EXE_EXTENSION)
        }
    }

    pub fn client(&self, action: &str) -> Command {
        let mut command = isolated(self.program(CLIENT));
        command.arg(action).env("LUSTRUM_HOME", self.home_folder());
        if let Some(versions) = self.fake_versions {
            command.env(VERSIONS, versions);
        }
        command
    }

    /// Runs a `lustrumd` of these versions for this home, wherever it is installed.
    pub fn run_fake(&self, versions: &'static str) -> Staying {
        let other = Self::of_fake(versions).with_home_of(self);
        let mut command = isolated(other.program(SERVICE));
        command.env("LUSTRUM_HOME", self.home_folder()).env(VERSIONS, versions);
        let process = command.stdin(Stdio::null()).spawn().unwrap();
        let running = Staying::of(process, Some(other));
        eventually("the fake service listens", || self.is_connected_to());
        running
    }

    pub fn is_connected_to(&self) -> bool {
        Stream::connect(&self.state_folder()).is_ok()
    }

    fn state_folder(&self) -> PathBuf {
        self.home_folder().join("state")
    }

    /// The IDs and command lines of everything that runs with this home, workers and clients included.
    fn processes(&self, is_wanted: impl Fn(&sysinfo::Process) -> bool) -> Vec<(u32, Vec<OsString>)> {
        // The temporary folder can be behind a link, which a relative path leads past.
        let home = self.home_folder();
        let homes = [fs::canonicalize(&home).unwrap(), home].map(|home| {
            let mut variable = OsString::from("LUSTRUM_HOME=");
            variable.push(home);
            variable
        });
        let mut system = System::new().unwrap();
        let details = ProcessRefreshKind::nothing()
            .without_tasks()
            .with_cmd(UpdateKind::Always)
            .with_environ(UpdateKind::Always);
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, details);
        let processes = system.processes().iter().filter(|(_, process)| {
            homes.iter().any(|home| process.environ().contains(home))
                && !matches!(process.status(), ProcessStatus::Zombie | ProcessStatus::Dead)
                && is_wanted(process)
        });
        processes
            .map(|(id, process)| (id.as_u32(), process.cmd().to_vec()))
            .collect()
    }

    pub fn services(&self) -> Vec<u32> {
        let services = self.processes(|process| {
            let [program] = process.cmd() else {
                return false;
            };
            PathBuf::from(program).file_stem().is_some_and(|name| name == SERVICE)
        });
        services.into_iter().map(|(id, _)| id).collect()
    }

    /// Any others were too late, and are about to end.
    #[track_caller]
    pub fn only_service(&self) -> u32 {
        let started = Instant::now();
        loop {
            let services = self.services();
            let connection = Stream::connect(&self.state_folder());
            if let ([service], Ok(_)) = (&services[..], &connection) {
                return *service;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "{} services instead of one that can be connected to.\nConnection: {connection:?}\nProcesses: {:#?}",
                services.len(),
                self.processes(|_| true)
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        if self.shared_home.is_some() {
            return;
        }
        // One that is ended may just have started another one.
        for _ in 0..100 {
            let processes = self.processes(|_| true);
            if processes.is_empty() {
                return;
            }
            for (id, _) in processes {
                let _ = with_process(id, sysinfo::Process::kill);
            }
            thread::sleep(Duration::from_millis(20));
        }
        eprintln!("a process of {} is left behind", self.home.path().display());
    }
}

pub fn working_folder_of(id: u32) -> PathBuf {
    let id = Pid::from_u32(id);
    let mut system = System::new().unwrap();
    let details = ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[id]), true, details);
    system.process(id).unwrap().cwd().unwrap().to_owned()
}

/// A process that runs until this is dropped, unless something else ends it.
pub struct Staying {
    process: Mutex<Child>,
    _input: Option<ChildStdin>,
    _programs: Option<Installation>,
}

impl Staying {
    /// Waits until the client is connected.
    pub fn start(mut client: Command) -> Self {
        Self::start_with(&mut client, |_| {})
    }

    /// `prepare` is called before a client that has to be told does anything.
    pub fn start_with(client: &mut Command, prepare: impl FnOnce(&Child)) -> Self {
        client.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut process = client.spawn().unwrap();
        prepare(&process);
        process.stdin.as_mut().unwrap().write_all(b"\n").unwrap();
        let mut output = BufReader::new(process.stdout.take().unwrap());
        let staying = Self::of(process, None);
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        assert!(line.starts_with("version "), "{line}");
        staying
    }

    fn of(mut process: Child, programs: Option<Installation>) -> Self {
        Self {
            _input: process.stdin.take(),
            process: Mutex::new(process),
            _programs: programs,
        }
    }

    pub fn has_ended(&self) -> bool {
        self.process.lock().unwrap().try_wait().unwrap().is_some()
    }
}

impl Drop for Staying {
    fn drop(&mut self) {
        let process = self.process.get_mut().unwrap();
        let _ = process.kill();
        let _ = process.wait();
    }
}

/// What the client says about the service that it is connected to.
pub fn success_of(client: Command) -> String {
    let output = output_of(client);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success() && errors.is_empty(), "{errors}");
    let service = String::from_utf8(output.stdout).unwrap();
    assert!(service.starts_with("version "), "{service}");
    service
}

pub fn failure_of(client: impl BorrowMut<Command>) -> String {
    let output = output_of(client);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    String::from_utf8(output.stderr).unwrap()
}

/// Everything until both pipes are closed, which only happens once nobody else has them open either.
pub fn output_of(mut client: impl BorrowMut<Command>) -> Output {
    let client = client.borrow_mut();
    client
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut process = client.spawn().unwrap();
    let (sender, outputs) = mpsc::channel();
    let pipes: [Box<dyn Read + Send>; 2] = [
        Box::new(process.stdout.take().unwrap()),
        Box::new(process.stderr.take().unwrap()),
    ];
    for (index, mut pipe) in pipes.into_iter().enumerate() {
        let sender = sender.clone();
        thread::spawn(move || {
            let mut output = Vec::new();
            pipe.read_to_end(&mut output).unwrap();
            let _ = sender.send((index, output));
        });
    }
    let mut output = [Vec::new(), Vec::new()];
    for _ in 0..2 {
        match outputs.recv_timeout(PATIENCE) {
            Ok((index, bytes)) => output[index] = bytes,
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                kill(process.id());
                panic!("the output of the client is still open");
            }
        }
    }
    let [stdout, stderr] = output;
    let status = process.wait().unwrap();
    Output { status, stdout, stderr }
}

pub fn in_terminal(client: Command) -> portable_pty::CommandBuilder {
    let mut command = portable_pty::CommandBuilder::new(client.get_program());
    command.args(client.get_args());
    command.cwd(env::temp_dir());
    for (name, value) in client.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        }
    }
    command
}
