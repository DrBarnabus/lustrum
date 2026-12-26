use std::{env, fs, io::Write, path::Path, process::ExitCode};

use tempfile::TempDir;

pub const SYSTEMCTL: &str = "systemctl";

const TOLD: &str = "told";

/// Remembers what it was told, and accepts every unit.
pub fn run_systemctl() -> ExitCode {
    let arguments: Vec<_> = env::args().skip(1).collect();
    let told = env::current_exe().unwrap().with_file_name(TOLD);
    let mut told = fs::File::options().append(true).create(true).open(told).unwrap();
    writeln!(told, "{}", arguments.join(" ")).unwrap();
    if arguments.iter().any(|argument| argument == "show") {
        println!("LoadState=loaded");
    }
    ExitCode::SUCCESS
}

/// On Linux, it holds a `systemctl` too, and must be on the drive of this program.
pub fn folder() -> TempDir {
    let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    #[cfg(target_os = "linux")]
    fs::hard_link(env::current_exe().unwrap(), folder.path().join(SYSTEMCTL)).unwrap();
    folder
}

#[cfg(target_os = "linux")]
pub fn remove_systemctl(folder: &Path) {
    fs::remove_file(folder.join(SYSTEMCTL)).unwrap();
}

#[cfg(target_os = "linux")]
pub fn told_to_systemctl(folder: &Path) -> String {
    fs::read_to_string(folder.join(TOLD)).unwrap()
}

#[cfg(windows)]
mod place {
    use std::io;

    use winreg::RegKey;

    use super::Path;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Lustrum";

    fn registry(folder: &Path) -> io::Result<RegKey> {
        RegKey::load_app_key(folder.join("registry"), false)
    }

    pub fn read(folder: &Path) -> Option<String> {
        registry(folder).unwrap().open_subkey(RUN).ok()?.get_value(NAME).ok()
    }

    pub fn write(folder: &Path, program: &str) {
        let (run, _) = registry(folder).unwrap().create_subkey(RUN).unwrap();
        run.set_value(NAME, &program).unwrap();
    }
}

#[cfg(unix)]
mod place {
    use super::{Path, fs};

    const FILE: &str = if cfg!(target_os = "macos") {
        "io.github.drbarnabus.lustrumd.plist"
    } else {
        "lustrumd.service"
    };

    pub fn read(folder: &Path) -> Option<String> {
        fs::read_to_string(folder.join(FILE)).ok()
    }

    pub fn write(folder: &Path, program: &str) {
        fs::write(folder.join(FILE), program).unwrap();
    }
}

pub use place::{read, write};
