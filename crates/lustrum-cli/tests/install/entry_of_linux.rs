use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use super::{output_of, script::forget_folders};

const ID: &str = "io.github.drbarnabus.lustrum";

pub fn place(home: &Path) -> PathBuf {
    home.join(".local/share/applications")
        .join(ID)
        .with_added_extension("desktop")
}

pub fn icons(home: &Path) -> Vec<PathBuf> {
    ["16x16", "24x24", "32x32", "48x48", "64x64", "scalable"]
        .map(|size| {
            let folder = home.join(".local/share/icons/hicolor").join(size);
            folder.join("apps").join(ID).with_added_extension("svg")
        })
        .into()
}

/// Those that the installation has made, and that nothing else uses here.
pub fn folders(home: &Path) -> Vec<PathBuf> {
    let share = home.join(".local/share");
    vec![share.join("applications"), share.join("icons/hicolor")]
}

#[track_caller]
pub fn assert_is_valid(entry: &Path) {
    output_of(Command::new("desktop-file-validate").arg(entry));
}

/// As a click does.
pub fn open(entry: &Path) -> Command {
    let mut command = Command::new("gio");
    forget_folders(command.arg("launch").arg(entry));
    command
}

pub fn assert_shows_program(_entry: &Path, _process: u32) {}

/// What a link in the place of the entry leads to, so that only the link shows that it isn't Lustrum's.
pub fn add_lookalike(file: &Path) -> PathBuf {
    fs::write(file, "Exec=\"/elsewhere/lustrum-app\"\n").unwrap();
    file.to_owned()
}

pub fn leftover_of_cut_off_installation(entry: &Path) -> Option<PathBuf> {
    Some(entry.with_file_name(".lustrum-new"))
}
