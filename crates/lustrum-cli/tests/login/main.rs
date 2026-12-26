#![allow(
    clippy::panic,
    clippy::unwrap_used,
    reason = "clippy.toml allows them only in test functions, not in their helpers"
)]

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
mod system;

use std::{
    env::{self, consts::EXE_EXTENSION},
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use tempfile::TempDir;

const PATIENCE: Duration = Duration::from_secs(30);

/// Longer than a system would take to start again what has ended.
const REST: Duration = Duration::from_secs(12);

/// Every character that some format treats in its own way and that all of them can store.
const AWKWARD: &str = "été & 100%d $HOME; #1";

/// Anywhere else, this would change what somebody's computer starts.
fn assert_is_a_ci_machine() {
    let is = |name: &str, value: &str| env::var(name).is_ok_and(|found| found == value);
    assert!(
        is("GITHUB_ACTIONS", "true") && is("RUNNER_ENVIRONMENT", "github-hosted"),
        "this changes the real login start, so it only runs on a machine that GitHub hosts"
    );
}

/// The real programs, with the real login start and state folder. The state folder is left behind.
struct Installation {
    folder: TempDir,
}

impl Installation {
    fn new() -> Self {
        assert_is_a_ci_machine();
        let state = env::home_dir().unwrap().join(".local").join("state").join("lustrum");
        assert!(!state.exists() && !system::is_registered(), "Lustrum is installed here");
        let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let installation = Self { folder };
        fs::create_dir(installation.programs()).unwrap();
        let built = Path::new(env!("CARGO_BIN_EXE_lustrum"));
        for name in ["lustrum", "lustrumd"] {
            let program = built.with_file_name(name).with_extension(EXE_EXTENSION);
            fs::copy(program, installation.program(name)).unwrap();
        }
        installation
    }

    fn programs(&self) -> PathBuf {
        self.folder.path().join(AWKWARD)
    }

    fn program(&self, name: &str) -> PathBuf {
        self.programs().join(name).with_extension(EXE_EXTENSION)
    }

    /// Only the shell of the user has these variables, and not what the system starts.
    fn lustrum(&self, command: &str) -> String {
        let output = Command::new(self.program("lustrum"))
            .args(["service", command])
            .env_remove("LUSTRUM_HOME")
            .env("XDG_CONFIG_HOME", self.folder.path().join("config"))
            .env("XDG_DATA_HOME", self.folder.path().join("data"))
            .env("CLAUDE_CONFIG_DIR", self.folder.path().join("claude"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{command}: {output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn database(&self) -> PathBuf {
        self.folder.path().join("data").join("lustrum").join("lustrum.db")
    }

    fn assert_stays_stopped(&self) {
        assert_eq!(self.lustrum("stop"), "The service has stopped.\n");
        thread::sleep(REST);
        assert_eq!(self.lustrum("stop"), "The service wasn't running.\n");
    }
}

impl Drop for Installation {
    fn drop(&mut self) {
        system::forget();
        for command in ["disable", "stop"] {
            let _ = Command::new(self.program("lustrum"))
                .args(["service", command])
                .output();
        }
    }
}

#[track_caller]
fn eventually(what: &str, happens: impl Fn() -> bool) {
    let started = Instant::now();
    while !happens() {
        assert!(started.elapsed() < PATIENCE, "still waiting: {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[track_caller]
fn output_of(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
#[ignore = "it changes the real login start, so it only runs on a CI machine"]
fn the_system_starts_the_service_at_login() {
    let installation = Installation::new();
    let service = installation.program("lustrumd");

    for _ in 0..2 {
        let message = installation.lustrum("enable");
        assert!(message.starts_with("Lustrum starts when you log in.\n"), "{message}");
        system::assert_is_registered(&service);
    }

    system::start_as_at_login();
    eventually("the folders of the shell are used", || installation.database().exists());
    eventually("the service answers", || {
        installation.lustrum("start").starts_with("The service is running")
    });
    system::assert_has_started(&service);
    installation.assert_stays_stopped();

    installation.lustrum("start");
    system::start_again();
    system::assert_has_found_another();
    installation.assert_stays_stopped();

    system::forget();
    let message = installation.lustrum("disable");
    assert!(message.starts_with("Lustrum no longer starts"), "{message}");
    assert!(!system::is_registered());
}
