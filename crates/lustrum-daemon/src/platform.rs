#![allow(unsafe_code)]

use std::{fs, io, path::Path, process::Command};

/// A folder that already exists keeps its permissions.
pub fn create_private_folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// Ends the process at once. An ordinary exit first runs clean-up code that isn't safe while other threads are busy
/// in DuckDB.
#[cfg(unix)]
pub fn exit_now(code: u8) -> ! {
    // SAFETY: `_exit` has no preconditions.
    unsafe { libc::_exit(code.into()) }
}

#[cfg(windows)]
pub fn exit_now(code: u8) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};

    // SAFETY: the handle from `GetCurrentProcess` is always valid and may always end the process.
    unsafe { TerminateProcess(GetCurrentProcess(), code.into()) };
    std::process::exit(code.into())
}

#[cfg(windows)]
pub fn without_console_window(command: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;

    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
pub fn without_console_window(command: &mut Command) -> &mut Command {
    command
}
