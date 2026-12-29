use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

use super::script::forget_folders;

const START_MENU: &str = r"Microsoft\Windows\Start Menu\Programs";

pub fn place(home: &Path) -> PathBuf {
    home.join(r"AppData\Roaming").join(START_MENU).join("Lustrum.lnk")
}

pub fn icons(_home: &Path) -> Vec<PathBuf> {
    Vec::new()
}

/// Those that the installation has made, and that nothing else uses here.
pub fn folders(_home: &Path) -> Vec<PathBuf> {
    Vec::new()
}

#[track_caller]
pub fn assert_is_valid(entry: &Path) {
    assert!(fs::metadata(entry).unwrap().len() > 0);
    // The workflow leaves this variable alone.
    let real = Path::new(&env::var_os("APPDATA").unwrap())
        .join(START_MENU)
        .join("Lustrum.lnk");
    assert!(!real.exists(), "it is in the Start menu of the real user");
}

/// As a click does.
pub fn open(entry: &Path) -> Command {
    let mut command = Command::new("cmd");
    forget_folders(command.args(["/c", "start", ""]).arg(entry));
    command
}

pub fn assert_shows_program(_entry: &Path, _process: u32) {}

/// What a link in the place of the entry leads to, so that only the link shows that it isn't Lustrum's.
pub fn add_lookalike(file: &Path) -> PathBuf {
    fs::write(file, "C:\\Users\\somebody\\.local\\bin\\lustrum-app.exe").unwrap();
    file.to_owned()
}

pub fn leftover_of_cut_off_installation(_entry: &Path) -> Option<PathBuf> {
    None
}
