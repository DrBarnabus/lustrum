#![allow(unsafe_code)]

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
    process::Command,
};

#[cfg(windows)]
use lustrum_protocol::DETACHED;

/// A folder that already exists keeps its permissions.
pub fn create_private_folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// The file is always whole, even if this is cut short. On macOS and Linux, nobody else may open it.
pub fn replace_file(path: &Path, text: &str) -> io::Result<()> {
    let new = path.with_added_extension("new");
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&new, path)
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

/// On Windows, `lustrumd` is a program without a console, because one would open a window at login. Whoever starts it in
/// a terminal still gets its log there, and can stop it with Ctrl+C.
#[cfg(windows)]
pub fn use_terminal_of_parent() {
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType},
        System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
            SetStdHandle,
        },
    };

    if std::env::var_os(DETACHED).is_some() {
        return;
    }
    let handles = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|name| {
        // SAFETY: it has no preconditions.
        (name, unsafe { GetStdHandle(name) })
    });
    // Without a terminal, a handle can only be used if it leads somewhere else.
    // SAFETY: a handle that isn't open has an unknown type, without any other effect.
    let redirected = handles.map(|(_, handle)| unsafe { GetFileType(handle) } != FILE_TYPE_UNKNOWN);
    // SAFETY: it has no preconditions, and fails without any other effect if there is no terminal.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    // Unless the parent said so in its own way, all of them lead to the terminal now.
    for ((name, handle), is_redirected) in handles.into_iter().zip(redirected) {
        if is_redirected {
            // SAFETY: the handle was open before, and attaching closes none.
            unsafe { SetStdHandle(name, handle) };
        }
    }
}

#[cfg(not(windows))]
pub fn use_terminal_of_parent() {}
