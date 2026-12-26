#![cfg_attr(windows, allow(unsafe_code))]

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[cfg(windows)]
const CURSOR_POSITION: &[u8] = b"\x1b[1;1R";

/// Does to clients what a sandbox would.
#[cfg(unix)]
pub fn keep_clients_from(state_folder: &Path) {
    use std::{
        fs::{self, Permissions},
        os::unix::fs::PermissionsExt,
    };

    fs::set_permissions(state_folder.join("lustrumd.sock"), Permissions::from_mode(0o000)).unwrap();
}

/// Does to clients what a sandbox would.
#[cfg(windows)]
pub fn keep_clients_from(state_folder: &Path) {
    let everyone = "*S-1-1-0:(R)";
    let output = std::process::Command::new("icacls")
        .arg(state_folder.join("lustrumd.pipe"))
        .args(["/deny", everyone])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// As another user can who saw the name while the service ran.
#[cfg(windows)]
pub fn take_pipe_name(state_folder: &Path) -> interprocess::local_socket::Listener {
    use interprocess::{
        local_socket::{GenericFilePath, ListenerOptions, prelude::*},
        os::windows::{local_socket::ListenerOptionsExt, security_descriptor::SecurityDescriptor},
    };

    let file = std::fs::read_to_string(state_folder.join("lustrumd.pipe")).unwrap();
    let name = file
        .split(['"', '\\'])
        .find(|part| part.starts_with("lustrum-"))
        .unwrap();
    let nobody = widestring::U16CString::from_str_truncate("D:P");
    ListenerOptions::new()
        .name(format!(r"\\.\pipe\{name}").to_fs_name::<GenericFilePath>().unwrap())
        .security_descriptor(SecurityDescriptor::deserialize(&nobody).unwrap())
        .create_sync()
        .unwrap()
}

/// Everything that the terminal shows, from now on.
pub fn read(terminal: &dyn portable_pty::MasterPty, input: &mut dyn std::io::Write) -> Arc<Mutex<Vec<u8>>> {
    #[cfg(windows)]
    input.write_all(CURSOR_POSITION).unwrap();
    #[cfg(unix)]
    let _ = input;
    let mut output = terminal.try_clone_reader().unwrap();
    let shown = Arc::new(Mutex::new(Vec::new()));
    let reading = Arc::clone(&shown);
    std::thread::spawn(move || {
        let mut part = [0; 1024];
        while let Ok(count @ 1..) = output.read(&mut part) {
            reading.lock().unwrap().extend_from_slice(&part[..count]);
        }
    });
    shown
}

/// Windows starts nothing in a new terminal until that has said where its cursor is, and waits until its output is read.
#[cfg(windows)]
pub fn serve(terminal: &dyn portable_pty::MasterPty) {
    use std::{io, thread};

    let mut input = terminal.take_writer().unwrap();
    let mut output = terminal.try_clone_reader().unwrap();
    input.write_all(CURSOR_POSITION).unwrap();
    thread::spawn(move || {
        let _ = io::copy(&mut output, &mut io::sink());
        drop(input);
    });
}

/// Whatever runs the tests can have turned it off for every process that it leads to.
#[cfg(windows)]
pub fn let_children_receive_ctrl_c() {
    // SAFETY: without a handler, it only changes whether this process and later children ignore Ctrl+C.
    let is_set = unsafe { windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0) };
    assert_ne!(is_set, 0);
}

#[cfg(windows)]
pub use job::Job;

#[cfg(windows)]
mod job {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::Child,
        ptr,
    };

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    /// Ends everything in it when it is dropped.
    pub struct Job(OwnedHandle);

    impl Job {
        pub fn new(allows_breakaway: bool) -> Self {
            // SAFETY: both arguments may be null.
            let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            assert!(!job.is_null());
            // SAFETY: the handle was just opened, and nothing else owns it.
            let job = Self(unsafe { OwnedHandle::from_raw_handle(job) });
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if allows_breakaway {
                limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            }
            // SAFETY: the handle is open, and `limits` is what this kind of information needs, with its size.
            let is_set = unsafe {
                SetInformationJobObject(
                    job.0.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size_of_val(&limits) as u32,
                )
            };
            assert_ne!(is_set, 0);
            job
        }

        pub fn add(&self, process: &Child) {
            // SAFETY: both handles are open.
            let is_added = unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process.as_raw_handle()) };
            assert_ne!(is_added, 0);
        }
    }
}
