use std::{
    env,
    ffi::OsString,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};

use super::{eventually, output_of};

pub fn place(home: &Path) -> PathBuf {
    home.join("Applications/Lustrum.app")
}

pub fn icons(_home: &Path) -> Vec<PathBuf> {
    Vec::new()
}

/// Those that the installation has made, and that nothing else uses here.
pub fn folders(home: &Path) -> Vec<PathBuf> {
    vec![home.join("Applications")]
}

#[track_caller]
pub fn assert_is_valid(entry: &Path) {
    let contents = entry.join("Contents");
    output_of(Command::new("plutil").arg("-lint").arg(contents.join("Info.plist")));
    assert!(fs::metadata(contents.join("Resources/lustrum.icns")).unwrap().len() > 0);
}

/// As a click does. The system doesn't pass on the variables of this process.
pub fn open(entry: &Path) -> Command {
    let mut variable = OsString::from("HOME=");
    variable.push(env::home_dir().unwrap());
    let mut command = Command::new("open");
    command.arg("--env").arg(variable).arg(entry);
    command
}

/// The Dock takes the name and the icon from the bundle that the system knows the process by.
#[track_caller]
pub fn assert_shows_program(entry: &Path, process: u32) {
    eventually("the system knows the app", || known_app(process).is_some());
    let app = known_app(process).unwrap();
    println!("{app}");
    assert!(app.contains("\"Lustrum\" ASN:"));
    assert!(app.contains("bundleID=\"io.github.drbarnabus.lustrum\""));
    let bundle = app.split_once("bundle path=\"").unwrap().1.split_once('"').unwrap().0;
    // The system can write an accent as a character of its own.
    let identity = |folder: &Path| fs::metadata(folder).map(|folder| (folder.dev(), folder.ino())).unwrap();
    assert_eq!(identity(Path::new(bundle)), identity(entry), "{bundle}");
}

/// The lines about one process. The first line for each has its name and its number in the list.
fn known_app(process: u32) -> Option<String> {
    let list = output_of(Command::new("lsappinfo").arg("list"));
    let mut apps: Vec<String> = Vec::new();
    for line in list.lines() {
        if line.contains("\" ASN:") {
            apps.push(String::new());
        }
        if let Some(app) = apps.last_mut() {
            app.push_str(line);
            app.push('\n');
        }
    }
    apps.into_iter().find(|app| app.contains(&format!("pid = {process} ")))
}

/// What a link in the place of the entry leads to, so that only the link shows that it isn't Lustrum's.
pub fn add_lookalike(folder: &Path) -> PathBuf {
    let file = folder.join("Contents/Info.plist");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "<string>io.github.drbarnabus.lustrum</string>").unwrap();
    file
}

pub fn leftover_of_cut_off_installation(entry: &Path) -> Option<PathBuf> {
    Some(entry.with_file_name(".lustrum-new.app").join("Contents/Info.plist"))
}
