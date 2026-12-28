//! Starts `lustrumd` for clients that find it not running, and replaces one that is older than they are.

mod login_start;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(unix, path = "unix.rs")]
mod platform;

use std::{
    env, fs,
    io::{self, ErrorKind},
    path::{self, Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

use crate::{Client, ClientError, Hello, Home, HomeError, client::Greeted, connection::ConnectError};
pub use login_start::{EnabledLoginStart, LOGIN_START};
use platform::Detached;

/// The exit code of a `lustrumd` that found another one running for the same home.
pub const ALREADY_RUNNING: u8 = 3;

/// Set for a `lustrumd` that must outlive the terminal of whoever started it, and so keeps away from it.
#[cfg(windows)]
pub const DETACHED: &str = "LUSTRUMD_DETACHED";

const START_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 5 });
const UPGRADE_LIMIT: Duration = Duration::from_secs(30);
/// An upgrade that takes longer has failed, unless its marker was renewed since.
const MARKER_LIFETIME: Duration = Duration::from_mins(5);
const TIME_BETWEEN_TRIES: Duration = Duration::from_millis(10);
/// It doubles with every start that found another `lustrumd`.
const LEAST_TIME_BETWEEN_STARTS: Duration = Duration::from_millis(100);
/// Longer than a `lustrumd` needs to find another one.
const MOST_TIME_BETWEEN_STARTS: Duration = Duration::from_secs(1);

/// These quote paths, so they are for whoever runs the client and not for a log.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ServiceError {
    #[error(transparent)]
    Home(#[from] HomeError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error("this program can't find its own folder, in which lustrumd should be: {0}")]
    OwnFolderUnknown(#[source] io::Error),
    #[error("lustrumd isn't beside this program, at {}. Install Lustrum again", .0.display())]
    Missing(PathBuf),
    #[error("lustrumd can't be started. Check that you may run {}: {error}", program.display())]
    NotStarted {
        program: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error(
        "lustrumd stopped as soon as it was started. Its latest log says why. It is in {}, or in the folder logs \
         beside the database. If there is none, lustrumd may not be allowed to write there, as in a sandbox",
        logs.display()
    )]
    Failed { logs: PathBuf },
    #[error(
        "lustrumd is starting, but isn't ready yet. It may have to update its database first, so try again in a \
         moment. Its log is in the folder logs beside the database"
    )]
    NotReady,
    #[error(
        "another lustrumd is running, but can't be reached. It may still be starting, stopping or updating its \
         database, so try again in a moment. If this goes on for several minutes, end the process lustrumd"
    )]
    Unreachable,
    #[error(
        "Lustrum is being upgraded. Try again in a moment. If no upgrade is running, delete {}",
        marker.display()
    )]
    Upgrading { marker: PathBuf },
    /// What `lustrumd` says about it.
    #[error("{0}")]
    LoginStart(String),
}

/// The service that belongs to a client: the one of its home, run by the `lustrumd` beside its own program.
#[derive(Debug, Clone)]
pub struct Service {
    state_folder: PathBuf,
    lustrum_home: Option<PathBuf>,
    program: PathBuf,
}

impl Service {
    /// Fails in a debug build unless `LUSTRUM_HOME` is set, so that it can't reach an installed copy.
    pub fn find() -> Result<Self, ServiceError> {
        let folder = own_folder().map_err(ServiceError::OwnFolderUnknown)?;
        Self::new(Home::read()?, &folder)
    }

    fn new(home: Home, programs: &Path) -> Result<Self, ServiceError> {
        Ok(Self {
            state_folder: home.state_folder()?,
            lustrum_home: home.lustrum,
            program: programs.join("lustrumd").with_extension(env::consts::EXE_EXTENSION),
        })
    }

    /// Connects to the service, which is started first if it isn't running, and replaced if it is older than this
    /// program and than the `lustrumd` beside it.
    pub fn connect(&self) -> Result<Client, ServiceError> {
        let mut start = Start::default();
        loop {
            let problem = match Greeted::connect(&self.state_folder) {
                Ok(greeted) if start.has_time() && greeted.service.is_older_than(&Hello::own().program_version) => {
                    let began = Instant::now();
                    if self.wait_for_upgrade()? {
                        start.allow_for(began.elapsed());
                        continue;
                    }
                    if !self.is_newer_than(&greeted.service) {
                        return Ok(greeted.into_client()?);
                    }
                    match greeted.stop() {
                        Ok(()) | Err(ClientError::Disconnected) => start.allow_for(began.elapsed()),
                        Err(error) => return Err(error.into()),
                    }
                    continue;
                }
                Ok(greeted) => return Ok(greeted.into_client()?),
                Err(error) if is_cured_by_a_start(&error) => error,
                Err(error) => return Err(error.into()),
            };
            if !start.has_time() {
                return Err(match problem {
                    ClientError::Connect(ConnectError::NotRunning) if start.is_under_way() => ServiceError::NotReady,
                    ClientError::Connect(ConnectError::NotRunning) => ServiceError::Unreachable,
                    problem => problem.into(),
                });
            }
            self.go_on(&mut start, problem)?;
            thread::sleep(TIME_BETWEEN_TRIES);
        }
    }

    /// Whether there was one to stop.
    pub fn stop(&self) -> Result<bool, ServiceError> {
        self.stop_unless(|_| false)
    }

    /// Stops the service, if it runs, and starts it again. One that is newer than this program is left alone.
    pub fn restart(&self) -> Result<Client, ServiceError> {
        self.stop_unless(is_newer_than_this_program)?;
        self.connect()
    }

    fn stop_unless(&self, is_left_alone: impl Fn(&Hello) -> bool) -> Result<bool, ServiceError> {
        let mut start = Start::default();
        start.set_time_limit();
        loop {
            let stopped = Greeted::connect(&self.state_folder).and_then(|greeted| {
                if is_left_alone(&greeted.service) {
                    return Err(ClientError::OtherVersion(greeted.service));
                }
                greeted.stop()
            });
            match stopped {
                Ok(()) => return Ok(true),
                Err(ClientError::Connect(ConnectError::NotRunning)) => return Ok(false),
                Err(ClientError::Connect(ConnectError::Busy) | ClientError::Disconnected) if start.has_time() => {
                    thread::sleep(TIME_BETWEEN_TRIES);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Starts `lustrumd`, or looks at what has become of the one that was started.
    fn go_on(&self, start: &mut Start, problem: ClientError) -> Result<(), ServiceError> {
        let is_denied = matches!(problem, ClientError::Connect(ConnectError::Denied));
        let Some(process) = &mut start.process else {
            let now = Instant::now();
            if start.may_start_at.is_some_and(|time| now < time) {
                return Ok(());
            }
            if self.wait_for_upgrade()? {
                start.allow_for(now.elapsed());
                return Ok(());
            }
            start.process = match Detached::start(&self.program, self.lustrum_home.as_deref()) {
                Ok(process) => Some(process),
                Err(_) if is_denied => return Err(problem.into()),
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    return Err(ServiceError::Missing(self.program.clone()));
                }
                Err(error) => {
                    let program = self.program.clone();
                    return Err(ServiceError::NotStarted { program, error });
                }
            };
            start.started_at = Some(Instant::now());
            start.set_time_limit();
            return Ok(());
        };
        match process.exit_code() {
            Ok(None) => {}
            _ if is_denied => return Err(problem.into()),
            Ok(Some(code)) if ![0, i32::from(ALREADY_RUNNING)].contains(&code) => {
                let logs = self.state_folder.join("logs");
                return Err(ServiceError::Failed { logs });
            }
            // Another one is starting or stopping, or this one was stopped by another client.
            _ => start.start_again_soon(),
        }
        Ok(())
    }

    /// Otherwise, two clients that are newer than their own `lustrumd` could replace each other's service for ever.
    fn is_newer_than(&self, service: &Hello) -> bool {
        let mut command = Command::new(&self.program);
        command.arg("--version").stdin(Stdio::null()).stderr(Stdio::null());
        let output = platform::without_window(&mut command).output();
        let answer = output.ok().and_then(|output| String::from_utf8(output.stdout).ok());
        let version = answer.as_deref().and_then(|answer| answer.split_whitespace().last());
        version.is_some_and(|version| service.is_older_than(version))
    }

    /// Whether there was an upgrade to wait for.
    fn wait_for_upgrade(&self) -> Result<bool, ServiceError> {
        self.wait_for_upgrade_within(UPGRADE_LIMIT)
    }

    fn wait_for_upgrade_within(&self, limit: Duration) -> Result<bool, ServiceError> {
        let marker = self.program.with_file_name("lustrumd.upgrading");
        let started = Instant::now();
        let mut has_waited = false;
        while is_recent(&marker) {
            if started.elapsed() >= limit {
                return Err(ServiceError::Upgrading { marker });
            }
            has_waited = true;
            thread::sleep(TIME_BETWEEN_TRIES);
        }
        Ok(has_waited)
    }
}

#[derive(Default)]
struct Start {
    process: Option<Detached>,
    started_at: Option<Instant>,
    may_start_at: Option<Instant>,
    time_between_starts: Option<Duration>,
    gives_up_at: Option<Instant>,
}

impl Start {
    fn has_time(&self) -> bool {
        self.gives_up_at.is_none_or(|time| Instant::now() < time)
    }

    fn set_time_limit(&mut self) {
        self.gives_up_at.get_or_insert_with(|| Instant::now() + START_LIMIT);
    }

    /// Doesn't count time that was spent on something else.
    fn allow_for(&mut self, time: Duration) {
        self.gives_up_at = self.gives_up_at.map(|gives_up_at| gives_up_at + time);
    }

    fn start_again_soon(&mut self) {
        let time = self.time_between_starts.unwrap_or(LEAST_TIME_BETWEEN_STARTS);
        self.process = None;
        self.may_start_at = Some(Instant::now() + time);
        self.time_between_starts = Some(MOST_TIME_BETWEEN_STARTS.min(time * 2));
    }

    /// Whether the `lustrumd` that was started last has the locks, and not only not found out yet that another has.
    fn is_under_way(&mut self) -> bool {
        let is_running = matches!(self.process.as_mut().map(Detached::exit_code), Some(Ok(None)));
        is_running
            && self
                .started_at
                .is_some_and(|time| time.elapsed() >= MOST_TIME_BETWEEN_STARTS)
    }
}

fn is_newer_than_this_program(service: &Hello) -> bool {
    Hello::own().is_older_than(&service.program_version)
}

fn is_cured_by_a_start(error: &ClientError) -> bool {
    match error {
        ClientError::Connect(ConnectError::NotRunning | ConnectError::Busy) | ClientError::Disconnected => true,
        // On Windows, another user can have taken the name of a pipe whose service has gone.
        ClientError::Connect(ConnectError::Denied) => cfg!(windows),
        _ => false,
    }
}

/// A clock that was set back must not keep the marker for longer.
fn is_recent(marker: &Path) -> bool {
    let Ok(changed_at) = fs::metadata(marker).and_then(|marker| marker.modified()) else {
        return false;
    };
    let now = SystemTime::now();
    let age = now.duration_since(changed_at).unwrap_or_else(|error| error.duration());
    age < MARKER_LIFETIME
}

/// Where the program really is, if it was started through a link to it.
fn own_folder() -> io::Result<PathBuf> {
    let mut program = path::absolute(env::current_exe()?)?;
    if program.is_symlink() {
        program = fs::canonicalize(program)?;
    }
    program.pop();
    Ok(program)
}

#[cfg(test)]
mod tests {
    use std::{fs::File, iter, sync::mpsc};

    use tempfile::TempDir;

    use super::*;
    use crate::{
        ClientMessage, MAX_REQUEST_BYTES, ServiceMessage,
        connection::{Listener, Stream},
        frame::{self, Frame},
    };

    const PATIENCE: Duration = Duration::from_secs(60);

    fn service() -> (TempDir, Service) {
        let folder = tempfile::tempdir().unwrap();
        let home = Home {
            lustrum: Some(folder.path().to_owned()),
            user: None,
        };
        let service = Service::new(home, folder.path()).unwrap();
        (folder, service)
    }

    fn listen_for(service: &Service, converse: impl FnMut(Stream) + Send + 'static) {
        fs::create_dir(&service.state_folder).unwrap();
        let listener = Listener::open(&service.state_folder).unwrap();
        let clients = iter::from_fn(move || listener.accept().ok());
        thread::spawn(move || clients.for_each(converse));
    }

    fn stop_when_asked(stream: &Stream) {
        let mut stream = stream;
        Hello::exchange(stream).unwrap();
        let ClientMessage { id, .. } = frame::read(&mut stream).unwrap().unwrap();
        let answer = Frame::new(&ServiceMessage::Stopping { id }).unwrap();
        answer.write(&mut stream).unwrap();
    }

    fn denied() -> ClientError {
        ClientError::Connect(ConnectError::Denied)
    }

    #[test]
    fn what_answers_without_making_sense_does_not_lead_to_a_start() {
        let (_folder, service) = service();
        listen_for(&service, |stream| {
            frame::read_body(&mut &stream, MAX_REQUEST_BYTES).unwrap();
            Frame::new(&"nonsense").unwrap().write(&mut &stream).unwrap();
        });

        let error = service.connect().unwrap_err();

        assert!(
            matches!(error, ServiceError::Client(ClientError::InvalidAnswer)),
            "{error:?}"
        );
    }

    #[test]
    fn a_service_that_hangs_up_is_asked_to_stop_again() {
        let (_folder, service) = service();
        let mut clients = 0;
        listen_for(&service, move |stream| {
            clients += 1;
            if clients > 1 {
                stop_when_asked(&stream);
            }
        });

        assert!(service.stop().unwrap());
    }

    #[test]
    fn a_service_that_always_hangs_up_is_not_asked_to_stop_for_ever() {
        let (_folder, service) = service();
        listen_for(&service, drop);
        let (sender, stopped) = mpsc::channel();

        thread::spawn(move || sender.send(service.stop()));

        let error = stopped.recv_timeout(PATIENCE).unwrap().unwrap_err();
        assert!(
            matches!(error, ServiceError::Client(ClientError::Disconnected)),
            "{error:?}"
        );
    }

    #[test]
    fn nothing_is_started_again_until_its_time_has_come() {
        let (_folder, service) = service();
        let not_running = || ClientError::Connect(ConnectError::NotRunning);
        let mut start = Start {
            may_start_at: Some(Instant::now() + PATIENCE),
            ..Start::default()
        };

        service.go_on(&mut start, not_running()).unwrap();
        start.may_start_at = Some(Instant::now());
        let error = service.go_on(&mut start, not_running()).unwrap_err();

        assert!(matches!(error, ServiceError::Missing(_)), "{error:?}");
    }

    #[test]
    fn a_program_that_cannot_be_run_is_not_called_missing() {
        let (_folder, service) = service();
        fs::write(&service.program, "not a program").unwrap();

        let error = service.connect().unwrap_err();

        assert!(matches!(error, ServiceError::NotStarted { .. }), "{error:?}");
    }

    #[test]
    fn a_client_that_is_kept_out_is_told_so_whatever_becomes_of_a_start() {
        let (_folder, service) = service();
        let program = if cfg!(windows) {
            Path::new(&env::var_os("SystemRoot").unwrap()).join(r"System32\hostname.exe")
        } else {
            PathBuf::from("/usr/bin/true")
        };
        let mut process = Detached::start(&program, None).unwrap();
        while process.exit_code().unwrap().is_none() {
            thread::sleep(TIME_BETWEEN_TRIES);
        }
        let ended = Start {
            process: Some(process),
            ..Start::default()
        };

        for mut start in [Start::default(), ended] {
            let error = service.go_on(&mut start, denied()).unwrap_err();

            assert!(
                matches!(error, ServiceError::Client(ClientError::Connect(ConnectError::Denied))),
                "{error:?}"
            );
        }
    }

    #[test]
    fn time_spent_waiting_for_an_upgrade_is_not_taken_from_a_start() {
        let mut start = Start {
            gives_up_at: Some(Instant::now()),
            ..Start::default()
        };
        assert!(!start.has_time());

        start.allow_for(UPGRADE_LIMIT);

        assert!(start.has_time());
    }

    #[test]
    fn a_start_that_has_ended_is_not_under_way_however_long_ago_it_was() {
        let mut start = Start {
            started_at: Instant::now().checked_sub(MOST_TIME_BETWEEN_STARTS * 2),
            ..Start::default()
        };

        assert!(start.started_at.is_some() && !start.is_under_way());
    }

    #[test]
    fn an_upgrade_that_goes_on_for_too_long_is_reported_with_its_marker() {
        let (folder, service) = service();
        assert!(!service.wait_for_upgrade_within(Duration::ZERO).unwrap());
        let marker = folder.path().join("lustrumd.upgrading");
        File::create(&marker).unwrap();

        let error = service.wait_for_upgrade_within(Duration::ZERO).unwrap_err();

        assert!(error.to_string().contains(marker.to_str().unwrap()), "{error}");
        assert!(matches!(error, ServiceError::Upgrading { .. }));
    }

    #[test]
    fn a_marker_only_counts_for_a_while_whatever_the_clock_did() {
        let (folder, _) = service();
        let marker = folder.path().join("marker");
        let file = File::create(&marker).unwrap();
        let now = SystemTime::now();
        let [little, long] = [Duration::from_mins(4), Duration::from_mins(6)];

        for (changed_at, counts) in [
            (now, true),
            (now - little, true),
            (now + little, true),
            (now - long, false),
            (now + long, false),
        ] {
            file.set_modified(changed_at).unwrap();
            assert_eq!(is_recent(&marker), counts);
        }
        assert!(!is_recent(&folder.path().join("missing")));
    }

    #[test]
    fn the_time_between_starts_doubles_up_to_a_second() {
        let mut start = Start::default();

        for expected in [100, 200, 400, 800, 1000, 1000].map(Duration::from_millis) {
            let before = Instant::now();
            start.start_again_soon();
            let after = Instant::now();

            let may_start_at = start.may_start_at.unwrap();
            assert!(may_start_at >= before + expected && may_start_at <= after + expected);
        }
    }

    #[test]
    fn a_program_that_cannot_say_its_version_is_not_newer() {
        let (_folder, service) = service();

        assert!(!service.is_newer_than(&Hello {
            protocol_version: 1,
            program_version: "0.0.1".to_owned(),
        }));
    }
}
