#![cfg_attr(windows, allow(unsafe_code))]

use std::time::Duration;

use crate::support::with_process;

/// A `lustrumd` or a worker of one. On Windows, its ID isn't given to another process while this exists.
#[derive(Debug)]
pub struct Process {
    #[cfg(unix)]
    id: u32,
    /// In seconds. A later process with the same ID has another one.
    #[cfg(unix)]
    started_at: u64,
    #[cfg(windows)]
    process: std::os::windows::io::OwnedHandle,
}

#[cfg(unix)]
fn is_dead(process: &sysinfo::Process) -> bool {
    use sysinfo::ProcessStatus::{Dead, Zombie};

    matches!(process.status(), Dead | Zombie)
}

impl Process {
    /// `None` if it has already gone.
    pub fn find_child(id: u32, parent: u32) -> Option<Self> {
        let child = Self::open(id)?;
        let is_child = with_process(id, |process| {
            process.parent().is_some_and(|found| found.as_u32() == parent)
        });
        (is_child == Some(true)).then_some(child)
    }
}

#[cfg(windows)]
impl Process {
    pub fn open(id: u32) -> Option<Self> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};

        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};

        // SAFETY: `OpenProcess` has no preconditions.
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, id) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: the handle was opened above, isn't null and is owned by nothing else.
        let process = unsafe { OwnedHandle::from_raw_handle(handle) };
        Some(Self { process })
    }

    /// Returns whether it was still running.
    pub fn kill(&self) -> bool {
        use std::os::windows::io::AsRawHandle;

        use windows_sys::Win32::System::Threading::TerminateProcess;

        // SAFETY: the handle is open for as long as `self` exists.
        unsafe { TerminateProcess(self.process.as_raw_handle(), 1) != 0 }
    }

    pub fn has_gone_within(&self, limit: Duration) -> bool {
        use std::os::windows::io::AsRawHandle;

        use windows_sys::Win32::{Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject};

        // SAFETY: the handle is open for as long as `self` exists.
        let result = unsafe { WaitForSingleObject(self.process.as_raw_handle(), limit.as_millis() as u32) };
        result == WAIT_OBJECT_0
    }
}

#[cfg(unix)]
impl Process {
    pub fn open(id: u32) -> Option<Self> {
        let open = |process: &sysinfo::Process| {
            let started_at = process.start_time();
            (!is_dead(process)).then_some(Self { id, started_at })
        };
        with_process(id, open).flatten()
    }

    /// `None` if it has gone.
    fn with<T>(&self, action: impl FnOnce(&sysinfo::Process) -> T) -> Option<T> {
        let act = |process: &sysinfo::Process| {
            let is_same = process.start_time() == self.started_at && !is_dead(process);
            is_same.then(|| action(process))
        };
        with_process(self.id, act).flatten()
    }

    /// Returns whether it was still running.
    pub fn kill(&self) -> bool {
        self.with(sysinfo::Process::kill) == Some(true)
    }

    pub fn has_gone_within(&self, limit: Duration) -> bool {
        let started = std::time::Instant::now();
        while self.with(|_| ()).is_some() {
            if started.elapsed() > limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }
}

/// Without this, a worker would inherit the output on Windows and hold it open after its `lustrumd` has gone.
#[cfg(windows)]
pub fn keep_standard_output_from_children() {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

    // SAFETY: the handle of the standard output is open for as long as the process runs.
    let result = unsafe { SetHandleInformation(std::io::stdout().as_raw_handle(), HANDLE_FLAG_INHERIT, 0) };
    assert_ne!(result, 0);
}

#[cfg(unix)]
pub fn keep_standard_output_from_children() {}
