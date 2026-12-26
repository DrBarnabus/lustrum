#![allow(unsafe_code)]

use std::{
    fs, io,
    os::{
        fd::{BorrowedFd, RawFd},
        unix::process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread,
};

use rustix::{
    io::{FdFlags, fcntl_setfd},
    process::setsid,
};

/// A `lustrumd` that outlives this process, and that uses nothing of it.
pub struct Detached(Option<Child>);

impl Detached {
    pub fn start(program: &Path, lustrum_home: Option<&Path>) -> io::Result<Self> {
        let mut command = Command::new(program);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .current_dir("/");
        if let Some(home) = lustrum_home {
            command.env("LUSTRUM_HOME", home);
        }
        let inherited = open_files();
        let detach = move || -> io::Result<()> {
            setsid()?;
            for file in &inherited {
                // SAFETY: it is only borrowed to set a flag, which fails without any other effect if it isn't open.
                let file = unsafe { BorrowedFd::borrow_raw(*file) };
                let _ = fcntl_setfd(file, FdFlags::CLOEXEC);
            }
            Ok(())
        };
        // SAFETY: `detach` only makes system calls, which is allowed between a fork and what follows it.
        let process = unsafe { command.pre_exec(detach) }.spawn()?;
        Ok(Self(Some(process)))
    }

    /// `None` while it runs.
    pub fn exit_code(&mut self) -> io::Result<Option<i32>> {
        let status = self.0.as_mut().map(Child::try_wait).transpose()?.flatten();
        Ok(status.map(|status| status.code().unwrap_or(-1)))
    }
}

/// A process that has ended stays behind until whoever started it has asked for its exit code.
impl Drop for Detached {
    fn drop(&mut self) {
        if let Some(mut process) = self.0.take()
            && matches!(process.try_wait(), Ok(None))
        {
            let _ = thread::Builder::new()
                .name("lustrumd".to_owned())
                .spawn(move || process.wait());
        }
    }
}

/// All but the standard ones, which are replaced.
fn open_files() -> Vec<RawFd> {
    const USUAL_LIMIT: RawFd = 1024;
    let Ok(files) = fs::read_dir("/dev/fd") else {
        return (3..USUAL_LIMIT).collect();
    };
    let numbers = files.filter_map(|file| file.ok()?.file_name().to_str()?.parse::<RawFd>().ok());
    numbers.filter(|number| *number > 2).collect()
}

pub fn without_window(command: &mut Command) -> &mut Command {
    command
}
