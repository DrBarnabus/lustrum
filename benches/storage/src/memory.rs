use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use lustrum_daemon::Supervisor;
use sysinfo::{Pid, ProcessesToUpdate, System};

use crate::{error::Error, output::mebibytes};

const TIME_BETWEEN_LOOKS: Duration = Duration::from_millis(20);
const TIME_TO_SETTLE: Duration = Duration::from_secs(5);

pub const MEMORY_COLUMNS: [&str; 2] = if cfg!(windows) {
    ["Private bytes", "Working set"]
} else {
    ["Virtual size", "Resident set"]
};

#[derive(Debug, Clone, Copy, Default)]
pub struct Memory {
    /// Private bytes on Windows, and the whole address space elsewhere.
    own: u64,
    resident: u64,
}

impl Memory {
    fn of(system: &mut System, process: u32) -> Option<Self> {
        let process = Pid::from_u32(process);
        system.refresh_processes(ProcessesToUpdate::Some(&[process]), true);
        system.process(process).map(|process| Self {
            own: process.virtual_memory(),
            resident: process.memory(),
        })
    }

    pub fn highest(self, other: Self) -> Self {
        Self {
            own: self.own.max(other.own),
            resident: self.resident.max(other.resident),
        }
    }

    pub fn cells(self) -> [String; 2] {
        [self.own, self.resident].map(mebibytes)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Watched {
    pub afterwards: Memory,
    /// As seen every 20 ms, so a shorter peak can be missed.
    pub highest: Memory,
}

/// Watches the supervisor's worker for as long as `work` takes.
pub fn watch<T>(supervisor: &Supervisor, work: impl FnOnce() -> Result<T, Error>) -> Result<(T, Watched), Error> {
    let is_done = &AtomicBool::new(false);
    let mut system = System::new()?;
    thread::scope(|scope| {
        let watching = scope.spawn(move || {
            let mut watched = Watched::default();
            loop {
                let was_done = is_done.load(Ordering::Relaxed);
                if let Some(memory) = supervisor.worker_id().and_then(|id| Memory::of(&mut system, id)) {
                    watched.afterwards = memory;
                    watched.highest = watched.highest.highest(memory);
                }
                if was_done {
                    return watched;
                }
                thread::sleep(TIME_BETWEEN_LOOKS);
            }
        });
        let result = work();
        is_done.store(true, Ordering::Relaxed);
        let watched = watching
            .join()
            .map_err(|_| Error::Unexpected("the thread that watches memory panicked"))?;
        Ok((result?, watched))
    })
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The memory of `lustrumd` some seconds after it started, with nothing asked of it.
pub fn of_idle_lustrumd(program: &Path, home: &Path) -> Result<Memory, Error> {
    let mut lustrumd = Running(
        Command::new(program)
            .env("LUSTRUM_HOME", home)
            // It would otherwise collect the user's own sessions.
            .env("CLAUDE_CONFIG_DIR", home.join("nowhere"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?,
    );
    let log = lustrumd.0.stderr.take();
    let mut log = BufReader::new(log.ok_or(Error::Unexpected("lustrumd has no standard error"))?);
    let mut line = String::new();
    while !line.contains("ready") {
        line.clear();
        if log.read_line(&mut line)? == 0 {
            return Err(Error::Unexpected("lustrumd stopped before it was ready"));
        }
    }
    thread::sleep(TIME_TO_SETTLE);
    Memory::of(&mut System::new()?, lustrumd.0.id()).ok_or(Error::Unexpected("lustrumd stopped while idle"))
}
