use std::{env::consts::OS, fs, process};

use lustrum_model::Timestamp;
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Process {
    /// `None` if this user may not know when it started.
    Running(Option<Start>),
    Gone,
    /// The system doesn't tell.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Start {
    pub at: Timestamp,
    /// Compared with this very process. Linux counts from when it was booted, which seems to move when the clock is set,
    /// and this doesn't.
    pub after_own_ms: Timestamp,
}

/// Processes of this machine at one moment.
#[derive(Debug)]
pub struct Processes {
    system: Option<System>,
    own_start: Option<Timestamp>,
}

impl Processes {
    /// Looks only for these.
    pub fn find(ids: &[u32]) -> Self {
        let own = process::id();
        let pids: Vec<_> = ids.iter().copied().chain([own]).map(Pid::from_u32).collect();
        // A new one each time, because it keeps the start of a process that it knows, even if another has taken its ID.
        let mut system = System::new().ok();
        if let Some(system) = &mut system {
            let only_the_start = ProcessRefreshKind::nothing().without_tasks();
            system.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, only_the_start);
        }
        // A look that failed finds nothing, not even this process.
        let system = system.filter(|system| system.process(Pid::from_u32(own)).is_some());
        let own_start = system
            .as_ref()
            .and_then(|system| start_of(system.process(Pid::from_u32(own))?));
        Self { system, own_start }
    }

    pub fn get(&self, id: u32) -> Process {
        let Some(system) = &self.system else {
            return Process::Unknown;
        };
        match system.process(Pid::from_u32(id)) {
            Some(process) if !matches!(process.status(), ProcessStatus::Zombie | ProcessStatus::Dead) => {
                let start = start_of(process).zip(self.own_start).map(|(at, own)| Start {
                    at,
                    after_own_ms: at - own,
                });
                Process::Running(start)
            }
            _ => Process::Gone,
        }
    }
}

fn start_of(process: &sysinfo::Process) -> Option<Timestamp> {
    let seconds = Timestamp::try_from(process.start_time()).ok()?;
    (seconds > 0).then(|| seconds.saturating_mul(1000))
}

/// What tells the processes of this machine from those of others.
#[derive(Debug)]
pub struct ThisMachine {
    /// The name of this kind of system in Node.js.
    pub system: &'static str,
    pub host: Option<String>,
    /// Only on Linux: the ID of the machine and the namespace of its processes, as `<id>:pid:[<number>]`.
    pub pid_namespace: Option<String>,
}

impl ThisMachine {
    pub fn read() -> Self {
        let system = match OS {
            "macos" => "darwin",
            "windows" => "win32",
            other => other,
        };
        Self {
            system,
            host: System::host_name().ok(),
            pid_namespace: (OS == "linux").then(pid_namespace).flatten(),
        }
    }
}

fn pid_namespace() -> Option<String> {
    let id = fs::read_to_string("/etc/machine-id").ok()?;
    let id = Some(id.trim()).filter(|id| !id.is_empty())?;
    let namespace = fs::read_link("/proc/self/ns/pid").ok()?;
    Some(format!("{id}:{}", namespace.to_str()?))
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn this_process_is_found_whatever_else_is_looked_for() {
        let own = process::id();
        for ids in [&[own][..], &[], &[own, u32::MAX]] {
            let start = match Processes::find(ids).get(own) {
                Process::Running(Some(start)) => start,
                other => panic!("{other:?}"),
            };
            assert_eq!(start.after_own_ms, 0);
            assert!((jiff::Timestamp::now().as_millisecond() - start.at).abs() < 60 * 60 * 1000);
        }
        assert_eq!(Processes::find(&[u32::MAX]).get(u32::MAX), Process::Gone);
    }

    #[test]
    fn a_look_that_does_not_find_this_process_says_nothing() {
        let failed = Processes {
            system: None,
            own_start: None,
        };

        assert_eq!(failed.get(process::id()), Process::Unknown);
    }

    #[test]
    #[cfg(windows)]
    fn a_process_that_does_not_say_when_it_started_is_running() {
        const IDLE: u32 = 0;

        assert_eq!(Processes::find(&[IDLE]).get(IDLE), Process::Running(None));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_process_that_has_ended_is_gone_even_if_its_parent_has_not_noticed() {
        use std::{
            process::Stdio,
            thread,
            time::{Duration, Instant},
        };

        let mut child = Command::new("cat").stdin(Stdio::piped()).spawn().unwrap();
        let id = child.id();
        let find = || Processes::find(&[id]).get(id);
        assert!(matches!(find(), Process::Running(_)));

        drop(child.stdin.take());

        let start = Instant::now();
        while find() != Process::Gone {
            assert!(start.elapsed() < Duration::from_secs(60), "it should be gone");
            thread::sleep(Duration::from_millis(10));
        }
        child.wait().unwrap();
    }

    #[test]
    fn this_machine_is_named_as_nodejs_names_it() {
        let (expected_system, program, arguments): (_, _, &[_]) = if cfg!(windows) {
            ("win32", "hostname", &[])
        } else if cfg!(target_os = "macos") {
            ("darwin", "uname", &["-n"])
        } else {
            ("linux", "uname", &["-n"])
        };
        let output = Command::new(program).args(arguments).output().unwrap();
        let expected = String::from_utf8_lossy(&output.stdout);

        let machine = ThisMachine::read();

        assert_eq!(machine.system, expected_system);
        let host = machine.host.unwrap();
        assert!(host.eq_ignore_ascii_case(expected.trim()), "{host} {expected}");
    }

    #[test]
    fn only_a_linux_machine_with_an_id_has_a_namespace_of_processes() {
        let has_id = fs::read_to_string("/etc/machine-id").is_ok_and(|id| !id.trim().is_empty());

        let namespace = ThisMachine::read().pid_namespace;

        assert_eq!(namespace.is_some(), cfg!(target_os = "linux") && has_id);
        if let Some(namespace) = namespace {
            let (id, processes) = namespace.split_once(':').unwrap();
            assert!(!id.is_empty());
            let number = processes.strip_prefix("pid:[").and_then(|rest| rest.strip_suffix(']'));
            assert!(number.unwrap().parse::<u64>().is_ok());
        }
    }
}
