#![cfg_attr(windows, allow(unsafe_code))]

use std::time::Duration;

use crate::support::with_process;
#[cfg(unix)]
use crate::support::{is_running, kill};

/// A worker, which is a child of another process. On Windows, its ID isn't given to another process while this exists.
#[derive(Debug)]
pub struct Worker {
    #[cfg(unix)]
    id: u32,
    #[cfg(windows)]
    process: std::os::windows::io::OwnedHandle,
}

impl Worker {
    /// `None` if it has already gone.
    pub fn find(id: u32, parent: u32) -> Option<Self> {
        let worker = Self::open(id)?;
        let is_child = with_process(id, |process| {
            process.parent().is_some_and(|found| found.as_u32() == parent)
        });
        (is_child == Some(true)).then_some(worker)
    }
}

#[cfg(windows)]
impl Worker {
    fn open(id: u32) -> Option<Self> {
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

    pub fn kill(&self) {
        use std::os::windows::io::AsRawHandle;

        use windows_sys::Win32::System::Threading::TerminateProcess;

        // SAFETY: the handle is open for as long as `self` exists.
        let result = unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
        assert_ne!(result, 0, "the worker had already gone");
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
impl Worker {
    fn open(id: u32) -> Option<Self> {
        is_running(id).then_some(Self { id })
    }

    pub fn kill(&self) {
        kill(self.id);
    }

    pub fn has_gone_within(&self, limit: Duration) -> bool {
        let started = std::time::Instant::now();
        while is_running(self.id) {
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
