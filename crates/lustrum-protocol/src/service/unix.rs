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
        Ok(Self(Some(Self::command(program, lustrum_home).spawn()?)))
    }

    fn command(program: &Path, lustrum_home: Option<&Path>) -> Command {
        let mut command = Command::new(program);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .current_dir("/");
        if let Some(home) = lustrum_home {
            command.env("LUSTRUM_HOME", home);
        }
        let end = end_of_open_files();
        let detach = move || -> io::Result<()> {
            setsid()?;
            for file in 3..end {
                // SAFETY: it is only borrowed to set a flag, which fails without any other effect if it isn't open.
                let file = unsafe { BorrowedFd::borrow_raw(file) };
                let _ = fcntl_setfd(file, FdFlags::CLOEXEC);
            }
            Ok(())
        };
        // SAFETY: `detach` only makes system calls, which is allowed between a fork and what follows it.
        unsafe { command.pre_exec(detach) };
        command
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

/// Beyond every file that is open now, or that another thread opens before the new process has begun. New files get the
/// lowest numbers that are free.
fn end_of_open_files() -> RawFd {
    const MOST_NEW_FILES: RawFd = 1024;
    let files = fs::read_dir("/dev/fd").into_iter().flatten();
    let numbers = files.filter_map(|file| file.ok()?.file_name().to_str()?.parse::<RawFd>().ok());
    numbers.max().unwrap_or(0).saturating_add(MOST_NEW_FILES)
}

pub fn without_window(command: &mut Command) -> &mut Command {
    command
}

#[cfg(test)]
mod tests {
    use std::{
        io::Read,
        time::{Duration, Instant},
    };

    use super::*;

    /// What another thread has just opened, and hasn't yet kept from new processes. macOS can't do both at once.
    #[test]
    fn a_file_that_is_opened_during_a_start_is_not_passed_on() {
        let mut command = Detached::command(Path::new("/bin/sleep"), None);
        command.arg("5");
        let (mut input, output) = io::pipe().unwrap();
        fcntl_setfd(&output, FdFlags::empty()).unwrap();

        let mut process = command.spawn().unwrap();
        drop(output);
        let started = Instant::now();
        input.read_to_end(&mut Vec::new()).unwrap();
        let waited = started.elapsed();
        process.kill().unwrap();
        process.wait().unwrap();

        assert!(
            waited < Duration::from_secs(2),
            "the new process held it open for {waited:?}"
        );
    }
}
