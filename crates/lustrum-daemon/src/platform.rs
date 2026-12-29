#![allow(unsafe_code)]

use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
    process::Command,
};

/// A folder that already exists keeps its permissions.
pub fn create_private_folder(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// The file is always whole, even if this is cut short, and no other file beside it is touched. On macOS and Linux,
/// nobody else may open it.
pub fn replace_file(path: &Path, text: &str) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    // The uninstall scripts delete what a crash leaves behind by the shape of this name.
    let (mut file, mut new) = tempfile::Builder::new()
        .prefix(".lustrum-")
        .suffix(".new")
        .make_in(folder, |new| options.open(new))?
        .into_parts();
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    // `tempfile`'s own `persist` fails on Windows while anyone has the target open.
    fs::rename(&new, path)?;
    new.disable_cleanup(true);
    Ok(())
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
pub fn use_terminal_of_parent() {
    #[cfg(windows)]
    if std::env::var_os(lustrum_protocol::DETACHED).is_some() {
        return;
    }
    lustrum_terminal::ParentTerminal::attach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn replacing_a_file_touches_nothing_beside_it() {
        let folder = tempfile::tempdir().unwrap();
        let (file, theirs) = (folder.path().join("notes.md"), folder.path().join("notes.md.new"));
        fs::write(&theirs, "theirs").unwrap();

        for text in ["first", "second"] {
            replace_file(&file, text).unwrap();

            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }

        assert_eq!(fs::read_to_string(theirs).unwrap(), "theirs");
        assert_eq!(names_in(folder.path()), ["notes.md", "notes.md.new"]);
    }

    #[test]
    fn a_file_that_somebody_has_open_is_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("notes.md");
        fs::write(&file, "old").unwrap();
        let reader = File::open(&file).unwrap();

        replace_file(&file, "new").unwrap();

        assert_eq!(io::read_to_string(reader).unwrap(), "old");
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(names_in(folder.path()), ["notes.md"]);
    }

    #[cfg(unix)]
    #[test]
    fn what_a_link_beside_the_file_leads_to_is_not_written_and_the_file_is_private() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let folder = tempfile::tempdir().unwrap();
        let (file, theirs) = (folder.path().join("notes.md"), folder.path().join("theirs"));
        fs::write(&theirs, "theirs").unwrap();
        symlink(&theirs, folder.path().join("notes.md.new")).unwrap();

        replace_file(&file, "text").unwrap();

        assert_eq!(fs::read_to_string(theirs).unwrap(), "theirs");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o077, 0);
    }

    #[test]
    fn nothing_is_left_behind_if_the_file_cannot_be_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("notes.md");
        fs::create_dir(&file).unwrap();

        assert!(replace_file(&file, "text").is_err());

        assert_eq!(names_in(folder.path()), ["notes.md"]);
    }
}
