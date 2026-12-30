use std::{
    collections::BTreeMap,
    path::Path,
    process,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::{error::Error, lustrumd::Running, output::mebibytes};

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

fn look_at(system: &mut System, process: u32) -> Option<(Memory, Duration)> {
    let process = Pid::from_u32(process);
    system.refresh_processes(ProcessesToUpdate::Some(&[process]), true);
    system.process(process).map(|process| {
        let memory = Memory {
            own: process.virtual_memory(),
            resident: process.memory(),
        };
        (memory, Duration::from_millis(process.accumulated_cpu_time()))
    })
}

/// What all threads of this process have used since it started.
pub fn processor_time_so_far() -> Result<Duration, Error> {
    processor_time_of(process::id())
}

/// The same for another process.
pub fn processor_time_of(process: u32) -> Result<Duration, Error> {
    let (_, processor_time) =
        look_at(&mut System::new()?, process).ok_or(Error::Unexpected("a process can't be examined"))?;
    Ok(processor_time)
}

/// The processor time of the service, its workers and the app.
pub struct ProcessorTimes {
    system: System,
    service: Pid,
    app: Pid,
    /// By process, because a worker can end and another one start.
    of_workers: BTreeMap<Pid, Duration>,
}

impl ProcessorTimes {
    pub fn of(service: u32, app: u32) -> Result<Self, Error> {
        Ok(Self {
            system: System::new()?,
            service: Pid::from_u32(service),
            app: Pid::from_u32(app),
            of_workers: BTreeMap::new(),
        })
    }

    /// Since each of them started. What a worker does between the last look and its end is missed. Fails if the service or
    /// the app has gone.
    pub fn look(&mut self) -> Result<[Duration; 3], Error> {
        let only_time = ProcessRefreshKind::nothing().with_cpu();
        self.system
            .refresh_processes_specifics(ProcessesToUpdate::All, true, only_time);
        let time_of = |id| {
            let process = self.system.process(id);
            let time = process.map(|process| Duration::from_millis(process.accumulated_cpu_time()));
            time.ok_or(Error::Unexpected("the service or the app has stopped"))
        };
        let (of_service, of_app) = (time_of(self.service)?, time_of(self.app)?);
        for (id, process) in self.system.processes() {
            if process.parent() == Some(self.service) {
                let time = Duration::from_millis(process.accumulated_cpu_time());
                self.of_workers.insert(*id, time);
            }
        }
        Ok([of_service, self.of_workers.values().sum(), of_app])
    }
}

impl Memory {
    pub fn own_mebibytes(self) -> f64 {
        self.own as f64 / f64::from(1 << 20)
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
    /// Of all its threads since it started.
    pub processor_time: Duration,
}

/// Watches a process for as long as `work` takes. `process` finds its ID, if it is running.
pub fn watch<T>(
    process: impl Fn() -> Option<u32> + Send,
    work: impl FnOnce() -> Result<T, Error>,
) -> Result<(T, Watched), Error> {
    let is_done = &AtomicBool::new(false);
    let mut system = System::new()?;
    thread::scope(|scope| {
        let watching = scope.spawn(move || {
            let mut watched = Watched::default();
            loop {
                let was_done = is_done.load(Ordering::Relaxed);
                if let Some((memory, processor_time)) = process().and_then(|id| look_at(&mut system, id)) {
                    watched.processor_time = processor_time;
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

/// The memory of `lustrumd` some seconds after it started, with nothing asked of it.
pub fn of_idle_lustrumd(program: &Path, home: &Path) -> Result<Memory, Error> {
    let lustrumd = Running::lustrumd(program, home)?;
    thread::sleep(TIME_TO_SETTLE);
    let (memory, _) =
        look_at(&mut System::new()?, lustrumd.id()).ok_or(Error::Unexpected("lustrumd stopped while idle"))?;
    Ok(memory)
}
