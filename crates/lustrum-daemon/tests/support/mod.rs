#![allow(dead_code)]

use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use lustrum_daemon::DataFolder;
use lustrum_model::{Source, SourceMode, SourceState};
use lustrum_store::Store;
use sysinfo::{Pid, ProcessStatus, ProcessesToUpdate, System};
use tempfile::TempDir;

const PATIENCE: Duration = Duration::from_secs(60);

pub struct Home {
    folder: TempDir,
}

impl Home {
    pub fn new() -> Self {
        let home = Self {
            folder: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(home.data().path()).unwrap();
        home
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
