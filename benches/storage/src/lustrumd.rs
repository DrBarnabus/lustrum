use std::{
    io::{self, BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::Duration,
};

use lustrum_model::Source;
use lustrum_protocol::{Client, ClientError, connection::ConnectError, stop_service};

use crate::error::Error;

const LONGEST_START: Duration = Duration::from_mins(2);

/// A running program of Lustrum, which is killed when this is dropped.
pub struct Running(Child);

impl Running {
    /// Its input only ends with it.
    pub fn until_its_input_ends(command: &mut Command) -> Result<Self, Error> {
        let command = command.stdin(Stdio::piped()).stdout(Stdio::null());
        Ok(Self(command.spawn()?))
    }

    /// The same for one that prints what it finds.
    pub fn with_output(command: &mut Command) -> Result<(Self, ChildStdout), Error> {
        let command = command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut running = Self(command.spawn()?);
        let output = running.0.stdout.take();
        Ok((running, output.ok_or(Error::Unexpected("a program has no output"))?))
    }

    /// Returns once it is ready.
    pub fn lustrumd(program: &Path, home: &Path) -> Result<Self, Error> {
        Self::until_it_logs("ready", program, home)
    }

    pub fn until_it_logs(words: &str, program: &Path, home: &Path) -> Result<Self, Error> {
        let mut running = Self(
            in_home(program, home)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()?,
        );
        let log = running.0.stderr.take();
        let mut log = BufReader::new(log.ok_or(Error::Unexpected("a program has no standard error"))?);
        let words = words.to_owned();
        let (sender, logged) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            while !line.contains(&words) {
                line.clear();
                if log.read_line(&mut line)? == 0 {
                    return Ok(0);
                }
            }
            let _ = sender.send(());
            // The program would have to wait if nobody read the rest.
            io::copy(&mut log, &mut io::sink())
        });
        match logged.recv_timeout(LONGEST_START) {
            Ok(()) => Ok(running),
            Err(RecvTimeoutError::Disconnected) => Err(Error::Unexpected("a program stopped before it was ready")),
            Err(RecvTimeoutError::Timeout) => Err(Error::Unexpected("a program was not ready within two minutes")),
        }
    }

    pub fn id(&self) -> u32 {
        self.0.id()
    }

    pub fn has_stopped(&mut self) -> Result<bool, Error> {
        Ok(self.0.try_wait()?.is_some())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A program of Lustrum that can only use this home.
pub fn in_home(program: &Path, home: &Path) -> Command {
    let mut command = Command::new(program);
    command
        .env("LUSTRUM_HOME", home)
        .env_remove("LUSTRUM_LOG")
        // Without a configuration, `lustrumd` would otherwise collect the user's own sessions.
        .env("CLAUDE_CONFIG_DIR", home.join("nowhere"));
    command
}

/// Escaped as JSON, a string means the same in TOML.
pub fn configuration(source: &Source) -> Result<String, Error> {
    let [name, path] = [&source.name, &source.path].map(serde_json::to_string);
    let mode: &str = source.mode.into();
    Ok(format!(
        "[[source]]\nname = {}\npath = {}\nmode = \"{mode}\"\n",
        name?, path?
    ))
}

pub fn state_folder(home: &Path) -> Result<PathBuf, Error> {
    let home = lustrum_protocol::Home {
        lustrum: Some(home.to_owned()),
        user: None,
    };
    let folder = home.state_folder();
    folder.map_err(|_| Error::Unexpected("the service has no state folder"))
}

/// Fails if the service would collect anything that isn't in its home.
pub fn connect(home: &Path) -> Result<Client, Error> {
    let client = Client::connect(&state_folder(home)?)?;
    let status = client.status()?.wait()?.value;
    let is_own = |path: &str| Path::new(path).starts_with(home);
    if status.sources.is_empty() || !status.sources.iter().all(|source| is_own(&source.path)) {
        return Err(Error::Unexpected("the service has other sources than it was given"));
    }
    Ok(client)
}

/// By a run that was killed. It would hold on to the folder.
pub fn stop_service_left_in(home: &Path) -> Result<(), Error> {
    match stop_service(&state_folder(home)?) {
        Err(ClientError::Connect(ConnectError::NotRunning)) => Ok(()),
        stopped => Ok(stopped?),
    }
}
