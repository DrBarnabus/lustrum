//! A folder with the program of a client in it, and beside it the `lustrumd` that such a client starts.

use std::{
    env::{self, consts::EXE_EXTENSION},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tempfile::TempDir;

use crate::{
    lustrumd::PATIENCE,
    platform::{Process, is_dead},
    support::{Home, WORKER_PROGRAM, eventually, isolated},
};

pub struct Programs {
    folder: TempDir,
    system: System,
}

/// While it exists, clients take it that `lustrumd` is being replaced, and wait instead of starting it.
pub struct Upgrade(PathBuf);

impl Drop for Upgrade {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl Programs {
    pub fn new() -> Self {
        let programs = Self {
            // Files can only be linked to within one drive.
            folder: tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap(),
            system: System::new().unwrap(),
        };
        fs::hard_link(env::current_exe().unwrap(), programs.client()).unwrap();
        fs::hard_link(WORKER_PROGRAM, programs.lustrumd()).unwrap();
        programs
    }

    fn client(&self) -> PathBuf {
        self.folder.path().join("client").with_extension(EXE_EXTENSION)
    }

    fn lustrumd(&self) -> PathBuf {
        self.folder.path().join("lustrumd").with_extension(EXE_EXTENSION)
    }

    pub fn client_of(&self, home: &Home) -> Command {
        let mut command = isolated(self.client());
        command.env("LUSTRUM_HOME", home.path());
        command
    }

    pub fn upgrade(&self) -> Upgrade {
        let marker = self.folder.path().join("lustrumd.upgrading");
        fs::write(&marker, "").unwrap();
        Upgrade(marker)
    }

    /// Without workers, which have arguments.
    fn services(&mut self) -> Vec<u32> {
        let folder = Path::new(self.folder.path().file_name().unwrap());
        let program = folder.join("lustrumd").with_extension(EXE_EXTENSION);
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .without_tasks()
                // Until a new process runs its own program, it can have the command line of its parent.
                .with_cmd(UpdateKind::Always),
        );
        let is_service = |process: &sysinfo::Process| match process.cmd() {
            [found] => Path::new(found).ends_with(&program) && !is_dead(process),
            _ => false,
        };
        let processes = self.system.processes().iter();
        let services = processes.filter(|(_, process)| is_service(process));
        services.map(|(id, _)| id.as_u32()).collect()
    }

    /// The only one that runs, if there is one. When several were started, all but one must give way by themselves.
    pub fn service(&mut self) -> Option<Process> {
        let started = Instant::now();
        loop {
            match self.services()[..] {
                [] => return None,
                [id] => {
                    let service = Process::open(id)?;
                    // Only now is it certain that the ID can't pass to another process.
                    return self.services().contains(&id).then_some(service);
                }
                ref several => assert!(
                    started.elapsed() < PATIENCE,
                    "{} lustrumd run at the same time for one database:\n{}",
                    several.len(),
                    self.describe_processes()
                ),
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    pub fn wait_for_service(&mut self) -> Process {
        let started = Instant::now();
        loop {
            if let Some(service) = self.service() {
                return service;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "no client starts lustrumd, or it isn't recognised. This runs instead:\n{}",
                self.describe_processes()
            );
            thread::sleep(Duration::from_micros(500));
        }
    }

    /// Everything that has to do with this folder, with the command lines that were last seen.
    fn describe_processes(&mut self) -> String {
        let only_programs = ProcessRefreshKind::nothing()
            .without_tasks()
            .with_exe(UpdateKind::Always);
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, only_programs);
        let folder = self.folder.path().file_name().unwrap().to_str().unwrap();
        let is_from_here = |process: &&sysinfo::Process| {
            let program = process.exe().map(Path::as_os_str);
            let mut texts = process.cmd().iter().map(OsString::as_os_str).chain(program);
            texts.any(|text| text.to_string_lossy().contains(folder))
        };
        let processes = self.system.processes().values().filter(is_from_here);
        let lines = processes.map(|process| {
            format!(
                "{}, child of {:?}, {:?}, started at {}, program {:?}, command line {:?}\n",
                process.pid(),
                process.parent(),
                process.status(),
                process.start_time(),
                process.exe(),
                process.cmd()
            )
        });
        lines.collect()
    }
}

/// No client may be left that could start another `lustrumd`.
impl Drop for Programs {
    fn drop(&mut self) {
        eventually("every lustrumd has gone", || {
            let services = self.services();
            for service in services.iter().filter_map(|id| Process::open(*id)) {
                service.kill();
            }
            services.is_empty()
        });
    }
}
