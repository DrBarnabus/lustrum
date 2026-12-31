#![allow(dead_code)]

mod claude;
pub mod placing;

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use lustrum_daemon::{Claim, DataFolder, Environment};
use lustrum_model::{Source, SourceMode, SourceState};
use lustrum_protocol as protocol;
use lustrum_store::Store;
use sysinfo::{Pid, ProcessStatus, ProcessesToUpdate, System};
use tempfile::TempDir;

pub use claude::Claude;

const PATIENCE: Duration = Duration::from_secs(60);

/// Only for whoever starts a worker. To collect, it must be started with [`lustrumd`].
pub const WORKER_PROGRAM: &str = env!("CARGO_BIN_EXE_lustrumd");

pub fn lustrumd() -> Command {
    isolated(WORKER_PROGRAM)
}

/// Leads to nobody, because nothing can listen there.
const DEAD_PROXY: &str = "http://127.0.0.1:0";

/// Whatever it does, it can't find the real folders of Claude Code or Lustrum, or reach the network.
pub fn isolated(program: impl AsRef<OsStr>) -> Command {
    let nowhere = Path::new(env!("CARGO_TARGET_TMPDIR")).join("nowhere");
    let mut command = Command::new(program);
    for variable in [
        "CLAUDE_CONFIG_DIR",
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_STATE_HOME",
    ] {
        command.env(variable, &nowhere);
    }
    command.env("ALL_PROXY", DEAD_PROXY).env("NO_PROXY", "");
    command.env_remove("LUSTRUM_HOME").env_remove("LUSTRUM_LOG");
    command
}

/// As the first start in this `LUSTRUM_HOME` would, without looking at the real environment.
pub fn claim(home: &Path) -> Claim {
    let environment = Environment {
        home: protocol::Home {
            lustrum: Some(home.to_owned()),
            user: None,
        },
        claude_config_dir: Some(home.join("nowhere")),
        ..Environment::default()
    };
    Claim::take(&environment).unwrap()
}

pub fn logged_by(process: &str, data: &DataFolder) -> String {
    logged_in(&data.logs(), process)
}

pub fn logged_in(folder: &Path, process: &str) -> String {
    let files = folder.read_dir().unwrap().map(|file| file.unwrap());
    let of_process = files.filter(|file| file.file_name().to_string_lossy().starts_with(process));
    of_process
        .map(|file| fs::read_to_string(file.path()).unwrap())
        .collect()
}

/// A made-up `LUSTRUM_HOME`, whose configuration names nothing but the made-up [`Claude`] folder in it.
pub struct Home {
    folder: TempDir,
}

impl Home {
    pub fn new() -> Self {
        let home = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(home.data().path()).unwrap();
        home.claude().write("projects/.keep", "");
        home.configure(&home.claude().as_source("home"));
        home
    }

    pub fn claude(&self) -> Claude {
        Claude::new(self.folder.path().join("claude"))
    }

    /// Replaces the whole configuration.
    pub fn configure(&self, config: &str) {
        fs::write(self.folder.path().join("config.toml"), config).unwrap();
    }

    pub fn path(&self) -> PathBuf {
        self.folder.path().to_owned()
    }

    /// Leaves the folder behind.
    pub fn keep(&mut self) -> PathBuf {
        self.folder.disable_cleanup(true);
        self.path()
    }

    pub fn data(&self) -> DataFolder {
        DataFolder::new(self.folder.path().join("data"))
    }

    pub fn store(&self) -> Store {
        Store::open(self.data().database()).unwrap()
    }
}

pub fn commit(store: &mut Store, name: &str) {
    store
        .register_source(&Source {
            name: name.to_owned(),
            path: format!("/home/sam/{name}"),
            agent_type: "claude-code".to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        })
        .unwrap();
}

#[track_caller]
pub fn eventually(what: &str, mut happens: impl FnMut() -> bool) {
    let started = Instant::now();
    while !happens() {
        assert!(started.elapsed() < PATIENCE, "still waiting: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

pub fn with_process<T>(id: u32, action: impl FnOnce(&sysinfo::Process) -> T) -> Option<T> {
    let id = Pid::from_u32(id);
    let mut system = System::new().unwrap();
    system.refresh_processes(ProcessesToUpdate::Some(&[id]), true);
    system.process(id).map(action)
}

/// Whether the process can still do anything. One that can't may not be reapable yet: on Linux, the main thread of a
/// killed process is a zombie before its other threads have gone.
pub fn is_running(id: u32) -> bool {
    with_process(id, |process| {
        !matches!(process.status(), ProcessStatus::Zombie | ProcessStatus::Dead)
    })
    .unwrap_or(false)
}

pub fn kill(id: u32) {
    assert_eq!(with_process(id, sysinfo::Process::kill), Some(true));
}

#[cfg(unix)]
pub fn terminate(id: u32) {
    let sent = with_process(id, |process| process.kill_with(sysinfo::Signal::Term));
    assert_eq!(sent, Some(Some(true)));
}
