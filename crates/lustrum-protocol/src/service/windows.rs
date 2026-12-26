#![allow(unsafe_code)]

use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    io::{self, ErrorKind},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::Command,
    ptr,
};

use widestring::{U16CString, U16String};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS,
        GetExitCodeProcess, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW, WaitForSingleObject,
    },
};

use super::DETACHED;

/// A `lustrumd` that outlives this process, and that uses nothing of it.
pub struct Detached(OwnedHandle);

impl Detached {
    /// The standard library lets a process inherit every handle that can be inherited, whoever opened it.
    pub fn start(program: &Path, lustrum_home: Option<&Path>) -> io::Result<Self> {
        let environment = environment(lustrum_home);
        let start = |flags| Self::start_with(flags, program, &environment);
        start(CREATE_BREAKAWAY_FROM_JOB).or_else(|error| match error.kind() {
            // The job may not allow it.
            ErrorKind::PermissionDenied => start(0),
            _ => Err(error),
        })
    }

    fn start_with(flags: u32, program: &Path, environment: &U16String) -> io::Result<Self> {
        let text = |text: &OsStr| U16CString::from_os_str(text).map_err(|_| io::Error::from(ErrorKind::InvalidInput));
        let mut command_line = OsString::from("\"");
        command_line.push(program);
        command_line.push("\"");
        let mut command_line = text(&command_line)?.into_vec_with_nul();
        let folder = text(program.ancestors().last().unwrap_or(program).as_os_str())?;
        let program = text(program.as_os_str())?;
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            // Without handles, so that it has no standard input, output or error.
            dwFlags: STARTF_USESTDHANDLES,
            ..STARTUPINFOW::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: every text ends with a zero, and the environment with two. All of them, and both structures, outlive
        // the call, and it may write to the command line and `process`.
        let is_started = unsafe {
            CreateProcessW(
                program.as_ptr(),
                command_line.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                flags | DETACHED_PROCESS | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast(),
                folder.as_ptr(),
                &raw const startup,
                &raw mut process,
            )
        };
        if is_started == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the call above has opened both handles, and nothing else owns them.
        let [process, _thread] =
            [process.hProcess, process.hThread].map(|handle| unsafe { OwnedHandle::from_raw_handle(handle) });
        Ok(Self(process))
    }

    /// `None` while it runs.
    pub fn exit_code(&mut self) -> io::Result<Option<i32>> {
        let process = self.0.as_raw_handle();
        // SAFETY: the handle is open for as long as `self` exists.
        if unsafe { WaitForSingleObject(process, 0) } != WAIT_OBJECT_0 {
            return Ok(None);
        }
        let mut code = 0;
        // SAFETY: as above, and `code` can be written to.
        if unsafe { GetExitCodeProcess(process, &raw mut code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(code.cast_signed()))
    }
}

/// Windows expects it to be sorted by name, whatever its case.
fn environment(lustrum_home: Option<&Path>) -> U16String {
    let mut variables: BTreeMap<_, _> = env::vars_os()
        .map(|(name, value)| (name.to_ascii_uppercase(), (name, value)))
        .collect();
    let mut set = |name: &str, value: OsString| variables.insert(name.into(), (name.into(), value));
    set(DETACHED, "1".into());
    if let Some(home) = lustrum_home {
        set("LUSTRUM_HOME", home.into());
    }
    let mut block = U16String::new();
    for (name, value) in variables.values() {
        block.push_os_str(name);
        block.push_str("=");
        block.push_os_str(value);
        block.push_str("\0");
    }
    block.push_str("\0\0");
    block
}

pub fn without_window(command: &mut Command) -> &mut Command {
    command.creation_flags(CREATE_NO_WINDOW)
}
