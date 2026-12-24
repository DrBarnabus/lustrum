#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

mod support;

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Output, Stdio},
};

use support::Home;

fn lustrumd() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lustrumd"));
    command.env_remove("LUSTRUM_HOME").stdin(Stdio::null());
    command
}

struct Running(Child);

impl Running {
    fn start(home: &Path) -> Self {
        let process = lustrumd()
            .env("LUSTRUM_HOME", home)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut running = Self(process);
        let log = BufReader::new(running.0.stderr.as_mut().unwrap());
        assert!(log.lines().any(|line| line.unwrap().contains("ready")));
        running
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[track_caller]
fn assert_refused(output: &Output, message: &str) {
    let log = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{log}");
    assert!(log.contains(message), "{log}");
    assert!(output.stdout.is_empty());
}

#[test]
fn it_does_not_start_without_a_home() {
    let elsewhere = tempfile::tempdir().unwrap();

    for home in [None, Some("")] {
        let mut command = lustrumd();
        command.current_dir(elsewhere.path());
        if let Some(home) = home {
            command.env("LUSTRUM_HOME", home);
        }
        assert_refused(&command.output().unwrap(), "LUSTRUM_HOME must be set");
    }

    assert_eq!(elsewhere.path().read_dir().unwrap().count(), 0);
}

#[test]
fn only_one_runs_for_a_data_folder() {
    let (home, other_home) = (Home::new(), Home::new());
    let first = Running::start(&home.path());

    let second = lustrumd().env("LUSTRUM_HOME", home.path()).output().unwrap();

    assert_refused(&second, "already running");
    drop(Running::start(&other_home.path()));
    drop(first);
    drop(Running::start(&home.path()));
}

#[test]
fn it_creates_the_data_folder_and_leaves_analytics_alone_until_asked() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("new");

    let running = Running::start(&home);

    let data = lustrum_daemon::DataFolder::new(home.join("data"));
    assert!(data.database().exists());
    assert!(!data.copy().exists());
    drop(running);
}

#[test]
fn a_newer_database_is_refused() {
    let home = Home::new();
    drop(home.store());
    rusqlite::Connection::open(home.data().database())
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();

    let output = lustrumd().env("LUSTRUM_HOME", home.path()).output().unwrap();

    assert_refused(&output, "schema version 99");
}

#[test]
fn the_worker_mode_is_hidden() {
    let help = lustrumd().arg("--help").output().unwrap();
    assert!(!String::from_utf8_lossy(&help.stdout).contains("worker"));
}

#[cfg(unix)]
#[test]
fn only_its_user_can_open_the_data_folder_it_creates() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let folder = tempfile::tempdir().unwrap();
    let data = folder.path().join("data");
    let mode = || fs::metadata(&data).unwrap().permissions().mode() & 0o777;

    drop(Running::start(folder.path()));
    assert_eq!(mode(), 0o700);

    fs::set_permissions(&data, fs::Permissions::from_mode(0o750)).unwrap();
    drop(Running::start(folder.path()));
    assert_eq!(mode(), 0o750);
}

#[cfg(unix)]
#[test]
fn it_stops_when_told_to() {
    let home = Home::new();
    let mut running = Running::start(&home.path());

    support::terminate(running.0.id());

    assert!(running.0.wait().unwrap().success());
    assert!(!home.data().database().with_extension("db-wal").exists());
}
