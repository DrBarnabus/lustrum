#[cfg(windows)]
use std::io::ErrorKind;
use std::{
    env::{self, consts::EXE_EXTENSION},
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use super::{
    checkout, entry, eventually, output_of,
    script::{Run, Script, Shell, Start, forget_folders},
    support::assert_is_a_ci_machine,
    system,
};

/// The quote and the accent are written to `folders.toml`, which the scripts read.
const DATA_HOME: &str = "Zoë's data";

const OTHER_DATA: &str = "other data";
const SEPARATE_COPY: &str = "separate copy";
const THEIRS: &str = "theirs";

const PROGRAMS: [&str; 3] = ["lustrum", "lustrumd", "lustrum-app"];

const NOTICES_OF_RELEASE: [&str; 3] = ["LICENSE-APACHE", "LICENSE-MIT", "THIRD-PARTY-NOTICES"];
const NOTICES_OF_CHECKOUT: [&str; 4] = ["LICENSE-APACHE", "LICENSE-INTER", "LICENSE-LITELLM", "LICENSE-MIT"];

/// An app that can't show its window ends within this.
const TIME_TO_FAIL: Duration = Duration::from_secs(5);

/// Longer than the app ever waits before it tries again.
const TIME_TO_CONNECT_AGAIN: Duration = Duration::from_secs(8);

/// A home folder that the workflow has made for this, on a computer that is otherwise real.
pub struct Machine {
    home: PathBuf,
    temporary: PathBuf,
}

/// Apart from everything that a scenario looks at.
pub fn folder_for_releases() -> PathBuf {
    made_up_home().with_file_name("releases")
}

fn made_up_home() -> PathBuf {
    assert_is_a_ci_machine();
    let temporary = fs::canonicalize(env::var_os("RUNNER_TEMP").unwrap()).unwrap();
    let home = env::home_dir().unwrap();
    assert!(
        fs::canonicalize(&home).unwrap().starts_with(&temporary),
        "HOME and USERPROFILE must be a folder in RUNNER_TEMP"
    );
    home
}

/// After a failure, which can have left anything behind, so that the next shell finds what the first one did.
#[cfg(windows)]
pub fn start_over() {
    let home = made_up_home();
    eventually("all programs have ended", || {
        let mut system = System::new().unwrap();
        system.refresh_processes(ProcessesToUpdate::All, true);
        let left = system.processes().values().filter(|process| {
            let name = process.name();
            name == "lustrum.exe" || name == "lustrumd.exe" || name == "lustrum-app.exe"
        });
        left.map(sysinfo::Process::kill).count() == 0
    });
    super::path::forget_login_start();
    for name in [DATA_HOME, OTHER_DATA, SEPARATE_COPY, THEIRS] {
        delete(&home.with_file_name(name));
    }
    // Not the home itself, because the tools that a build uses keep files of their own open there.
    for name in [".local", ".config", ".claude", ".claude-other"] {
        delete(&home.join(name));
    }
    delete(entry::place(&home).parent().unwrap());
}

/// Tries for a while, because Windows can hold a program for a moment after it has ended.
#[cfg(windows)]
fn delete(folder: &Path) {
    const TRIES: u32 = 60;
    for attempt in 1..=TRIES {
        match fs::remove_dir_all(folder) {
            Ok(()) => return,
            Err(error) if error.kind() == ErrorKind::NotFound => return,
            Err(error) if attempt == TRIES => {
                let left = files_in(folder);
                panic!("{} can't be deleted: {error}. Left are {left:?}", folder.display());
            }
            Err(_) => thread::sleep(Duration::from_millis(500)),
        }
    }
}

impl Machine {
    pub fn new() -> Self {
        let home = made_up_home();
        let machine = Self {
            temporary: home.parent().unwrap().to_owned(),
            home,
        };
        machine.assert_has_no_file();
        assert!(!system::is_registered(), "Lustrum is installed here");
        assert_eq!(services(), [], "a lustrumd runs here");
        machine
    }

    pub fn script(&self, shell: Shell, script: Script) -> Start {
        Start::new(shell, script, self.temporary.join(OTHER_DATA))
            .env("LUSTRUM_HOME", self.separate_copy())
            .env("XDG_DATA_HOME", self.data_home())
    }

    /// A command that a script has named.
    pub fn typed(&self, shell: Shell, line: String) -> Start {
        Start::typed(shell, line, self.temporary.join(OTHER_DATA))
            .env("LUSTRUM_HOME", self.separate_copy())
            .env("XDG_DATA_HOME", self.data_home())
    }

    /// Programs with these names and scripts, in a folder that has no others.
    #[cfg(unix)]
    pub fn made_up_tools(&self, tools: &[(&str, &str)]) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let folder = self.temporary.join("made-up tools");
        if folder.exists() {
            fs::remove_dir_all(&folder).unwrap();
        }
        fs::create_dir(&folder).unwrap();
        for (name, script) in tools {
            let tool = folder.join(name);
            fs::write(&tool, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
        }
        folder
    }

    fn separate_copy(&self) -> PathBuf {
        self.temporary.join(SEPARATE_COPY)
    }

    /// Cargo puts the programs there, without building again what is in the usual folder.
    pub fn other_build_output(&self) -> [(&'static str, PathBuf); 2] {
        [
            ("CARGO_TARGET_DIR", self.temporary.join("build output")),
            ("CARGO_BUILD_BUILD_DIR", checkout::folder().join("target")),
        ]
    }

    fn data_home(&self) -> PathBuf {
        self.temporary.join(DATA_HOME)
    }

    fn config(&self) -> PathBuf {
        self.home.join(".config").join("lustrum")
    }

    fn data(&self) -> PathBuf {
        self.data_home().join("lustrum")
    }

    /// `lustrum` itself says this, so every shell shows the same.
    #[track_caller]
    pub fn assert_installation_names_folders(&self, run: &Run) {
        for (what, folder) in [
            ("Configuration", self.config()),
            ("Database and logs", self.data()),
            ("Claude Code", self.home.join(".claude")),
        ] {
            run.assert_names_folder(what, &folder.display().to_string());
        }
    }

    #[track_caller]
    pub fn assert_removal_names_folders(&self, run: &Run, shell: Shell) {
        for (what, folder) in [
            ("Configuration", self.config()),
            ("Database and logs", self.data()),
            ("State", self.state()),
        ] {
            run.assert_names_folder(what, &shell.spelling_of(&folder));
        }
    }

    pub fn programs(&self) -> PathBuf {
        self.home.join(".local").join("bin")
    }

    pub fn program(&self, name: &str) -> PathBuf {
        self.programs().join(name).with_extension(EXE_EXTENSION)
    }

    fn state(&self) -> PathBuf {
        self.home.join(".local").join("state").join("lustrum")
    }

    fn notices(&self) -> PathBuf {
        let share = self.home.join(".local").join("share");
        share.join("doc").join("lustrum")
    }

    pub fn filter_of_app(&self) -> PathBuf {
        self.state().join("app-filter.json")
    }

    pub fn database(&self) -> PathBuf {
        self.data().join("lustrum.db")
    }

    fn client(&self, command: &str) -> Command {
        let mut client = Command::new(self.program("lustrum"));
        forget_folders(client.args(["service", command]));
        client
    }

    pub fn lustrum(&self, command: &str) -> String {
        output_of(&mut self.client(command))
    }

    pub fn enable_login_start(&self) {
        output_of(self.client("enable").env("XDG_DATA_HOME", self.data_home()));
        system::assert_is_registered(&self.program("lustrumd"));
    }

    /// The only service that runs, which must be the installed one.
    #[track_caller]
    pub fn service(&self) -> Pid {
        let services = services();
        let [(id, program)] = services.as_slice() else {
            panic!("there should be one service: {services:?}");
        };
        assert_eq!(
            fs::canonicalize(program).unwrap(),
            fs::canonicalize(self.program("lustrumd")).unwrap()
        );
        *id
    }

    /// From a release, as the notices tell.
    #[track_caller]
    pub fn assert_is_installed(&self, version: &str) {
        self.assert_is_installed_without_app(version);
        self.assert_has_app(version);
    }

    #[track_caller]
    pub fn assert_is_installed_from_checkout(&self, version: &str) {
        self.assert_has_command_line(version);
        self.assert_has_notices(&NOTICES_OF_CHECKOUT);
        self.assert_has_app(version);
    }

    #[track_caller]
    fn assert_has_app(&self, version: &str) {
        self.assert_says_version("lustrum-app", version);
        entry::assert_is_valid(&self.entry());
        let folder = self.entry().parent().unwrap().to_owned();
        assert_eq!(names_in(&folder).len(), 1, "something is left beside the entry");
        for file in entry::icons(&self.home) {
            assert!(fs::metadata(file).unwrap().len() > 0);
        }
    }

    #[track_caller]
    fn assert_says_version(&self, name: &str, version: &str) {
        let answer = output_of(Command::new(self.program(name)).arg("--version"));
        assert_eq!(answer.trim_end(), format!("{name} {version}"));
    }

    /// Whether the app is there makes no difference to this.
    #[track_caller]
    pub fn assert_is_installed_without_app(&self, version: &str) {
        self.assert_has_command_line(version);
        self.assert_has_notices(&NOTICES_OF_RELEASE);
    }

    /// Also none that only the other kind of installation has.
    #[track_caller]
    fn assert_has_notices(&self, names: &[&str]) {
        assert_eq!(names_in(&self.notices()), names);
        for name in names {
            assert!(fs::metadata(self.notices().join(name)).unwrap().len() > 0);
        }
    }

    #[track_caller]
    fn assert_has_command_line(&self, version: &str) {
        for name in ["lustrum", "lustrumd"] {
            self.assert_says_version(name, version);
        }
        self.service();
        let answer = self.lustrum("start");
        assert!(answer.contains(&format!("version {version} ")), "{answer}");
        self.assert_has_no_leftovers();
        assert!(!self.separate_copy().exists(), "LUSTRUM_HOME was used");
    }

    #[track_caller]
    pub fn assert_uses_the_folders_of_the_shell(&self) {
        assert!(self.database().exists());
        assert!(!self.temporary.join(OTHER_DATA).exists());
    }

    #[track_caller]
    fn assert_has_no_leftovers(&self) {
        let is_leftover =
            |name: &OsStr| name.to_string_lossy().starts_with(".lustrum-") || name == "lustrumd.upgrading";
        let leftovers: Vec<_> = names_in(&self.programs())
            .into_iter()
            .filter(|name| is_leftover(OsStr::new(name)))
            .collect();
        assert_eq!(leftovers, [""; 0]);
    }

    #[track_caller]
    pub fn assert_is_uninstalled(&self) {
        for name in PROGRAMS {
            assert!(!self.program(name).exists());
        }
        self.assert_has_no_entry();
        for folder in entry::folders(&self.home) {
            assert!(!folder.exists(), "{} is left", folder.display());
        }
        self.assert_has_no_leftovers();
        assert!(!self.notices().exists());
        assert!(!system::is_registered(), "it still starts at login");
        eventually("the service has ended", || services().is_empty());
    }

    /// It answers `--version`, but in its own way.
    pub fn add_foreign_program(&self, name: &str) -> PathBuf {
        let file = self.program(name);
        fs::create_dir_all(self.programs()).unwrap();
        let other = if cfg!(windows) {
            r"C:\Windows\System32\where.exe"
        } else {
            "/bin/ls"
        };
        fs::copy(other, &file).unwrap();
        file
    }

    /// As if the last removal had been killed after it moved the programs away.
    pub fn cut_off_removal(&self) {
        self.lustrum("stop");
        let folder = self.programs().join(".lustrum-killed");
        fs::create_dir(&folder).unwrap();
        for name in PROGRAMS {
            let program = self.program(name);
            fs::rename(&program, folder.join(program.file_name().unwrap())).unwrap();
        }
        // As fresh as this, it keeps every client from starting the service.
        fs::write(self.programs().join("lustrumd.upgrading"), "upgrading").unwrap();
    }

    pub fn entry(&self) -> PathBuf {
        entry::place(&self.home)
    }

    #[track_caller]
    pub fn assert_has_no_entry(&self) {
        for file in entry::icons(&self.home).into_iter().chain([self.entry()]) {
            assert!(!file.exists(), "{} is left", file.display());
        }
    }

    pub fn add_foreign_entry(&self) -> PathBuf {
        let entry = self.entry();
        let file = if cfg!(target_os = "macos") {
            entry.join("Contents/Info.plist")
        } else {
            entry
        };
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "somebody else's").unwrap();
        file
    }

    /// Half of an entry, where only some systems have one.
    pub fn cut_off_entry(&self) {
        if let Some(file) = entry::leftover_of_cut_off_installation(&self.entry()) {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "half").unwrap();
        }
    }

    /// A link of somebody else in the place of the entry.
    pub fn link_entry(&self) -> Link {
        let theirs = self.temporary.join(THEIRS);
        fs::create_dir(&theirs).unwrap();
        let target = theirs.join("entry");
        let file = entry::add_lookalike(&target);
        Link::new(self.entry(), &target, file)
    }

    /// The same for one of the icons, which only Linux has.
    #[cfg(target_os = "linux")]
    pub fn link_icon(&self) -> Link {
        let theirs = self.temporary.join(THEIRS);
        fs::create_dir(&theirs).unwrap();
        let file = theirs.join("icon");
        fs::write(&file, "their own").unwrap();
        let icon = entry::icons(&self.home).pop().unwrap();
        Link::new(icon, &file, file.clone())
    }

    /// As versions before the app have left it.
    pub fn delete_app(&self) {
        fs::remove_file(self.program("lustrum-app")).unwrap();
        for file in entry::icons(&self.home) {
            fs::remove_file(file).unwrap();
        }
        let entry = self.entry();
        if entry.is_dir() {
            fs::remove_dir_all(entry).unwrap();
        } else {
            fs::remove_file(entry).unwrap();
        }
    }

    /// The script looks for them before it installs the app, and knows them by name.
    #[cfg(target_os = "linux")]
    pub fn assert_script_knows_libraries_of_app(&self) {
        const OF_EVERY_SYSTEM: [&str; 8] = [
            "ld-linux-x86-64.so.2",
            "libc.so.6",
            "libdl.so.2",
            "libgcc_s.so.1",
            "libm.so.6",
            "libpthread.so.0",
            "librt.so.1",
            // The service needs it too.
            "libstdc++.so.6",
        ];
        let script = fs::read_to_string(checkout::folder().join("scripts/install.sh")).unwrap();
        let sections = output_of(Command::new("objdump").arg("-p").arg(self.program("lustrum-app")));
        let needed: Vec<_> = sections
            .lines()
            .filter_map(|line| line.trim().strip_prefix("NEEDED"))
            .map(str::trim)
            .collect();
        println!("The app needs {needed:?}.");
        assert!(needed.contains(&"libc.so.6"));
        for library in needed {
            assert!(
                OF_EVERY_SYSTEM.contains(&library) || script.contains(library),
                "{library}"
            );
        }
    }

    /// Opens the entry, which must start the installed program and nothing else.
    #[track_caller]
    pub fn open_app(&self) -> OpenApp {
        assert_eq!(processes("lustrum-app"), [], "the app runs already");
        let mut opening = entry::open(&self.entry());
        let opened = opening
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(opened.success(), "{opening:?}: {opened}");
        eventually("the app runs", || !processes("lustrum-app").is_empty());
        let started = processes("lustrum-app");
        let [(id, program)] = started.as_slice() else {
            panic!("there should be one app: {started:?}");
        };
        assert_eq!(
            fs::canonicalize(program).unwrap(),
            fs::canonicalize(self.program("lustrum-app")).unwrap()
        );
        entry::assert_shows_program(&self.entry(), id.as_u32());
        let app = OpenApp { id: *id };
        thread::sleep(TIME_TO_FAIL);
        app.assert_is_open();
        app
    }

    /// Whatever the app does while it stays open, there must be nothing left to start a service.
    #[track_caller]
    pub fn assert_is_uninstalled_beside(&self, app: OpenApp, run: &Run, shell: Shell) {
        thread::sleep(TIME_TO_CONNECT_AGAIN);
        assert_eq!(services(), [], "the app has started a service");
        app.assert_is_open();
        app.close();
        if shell.leaves_open_app() {
            run.assert_failed();
            run.assert_says("is still in use");
            self.delete_app_that_was_open();
        } else {
            run.assert_succeeded();
            run.assert_says("The app is still open.");
        }
        self.assert_is_uninstalled();
    }

    /// PowerShell can't delete a program that runs, so the script had to leave it there.
    pub fn delete_app_that_was_open(&self) {
        let folders: Vec<_> = names_in(&self.programs())
            .into_iter()
            .filter(|name| name.starts_with(".lustrum-"))
            .collect();
        let [folder] = folders.as_slice() else {
            panic!("there should be one folder: {folders:?}");
        };
        let folder = self.programs().join(folder);
        let files = files_in(&folder);
        assert!(
            matches!(files.as_slice(), [file] if file.ends_with("lustrum-app.exe")),
            "{files:?}"
        );
        eventually("the app can be deleted", || fs::remove_dir_all(&folder).is_ok());
    }

    /// The app stays.
    pub fn delete_programs(&self) {
        self.lustrum("stop");
        for name in ["lustrum", "lustrumd"] {
            eventually("the program can be deleted", || {
                fs::remove_file(self.program(name)).is_ok()
            });
        }
    }

    /// When each was written, too, so that a program that was replaced by the same one shows.
    pub fn contents_of_programs(&self) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
        let read = |name: String| {
            let file = self.programs().join(&name);
            let written = fs::metadata(&file).unwrap().modified().unwrap();
            (name, fs::read(&file).unwrap(), written)
        };
        names_in(&self.programs()).into_iter().map(read).collect()
    }

    /// Neither renaming nor deleting it is allowed for as long as this exists.
    #[cfg(windows)]
    pub fn hold(&self, name: &str) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 1;
        let mut options = fs::File::options();
        options.read(true).share_mode(FILE_SHARE_READ);
        options.open(self.program(name)).unwrap()
    }

    pub fn keep_connecting(&self) -> BusyClient {
        let program = self.program("lustrum");
        let is_done = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&is_done);
        let connecting = thread::spawn(move || {
            let mut answers = 0;
            while !stop.load(Ordering::Relaxed) {
                let mut client = Command::new(&program);
                forget_folders(client.args(["service", "start"]));
                // The program itself is away for a moment.
                if let Ok(output) = client.output() {
                    assert!(output.status.success(), "a client failed: {output:?}");
                    answers += 1;
                }
                thread::sleep(Duration::from_millis(20));
            }
            answers
        });
        BusyClient {
            is_done,
            connecting: Some(connecting),
        }
    }

    /// Services run for more than a minute here, and would then ask GitHub for the latest release. It has to be done again
    /// whenever the configuration was deleted.
    pub fn turn_off_update_check(&self) {
        self.configure("");
    }

    fn configure(&self, sources: &str) {
        fs::create_dir_all(self.config()).unwrap();
        let config = format!("[updates]\ncheck = false\n{sources}");
        fs::write(self.config().join("config.toml"), config).unwrap();
    }

    /// Some look like Lustrum's own, or are where those are.
    pub fn add_files_of_others(&self) -> Vec<PathBuf> {
        let data = self.data();
        let files = [
            data.join("Cargo.toml"),
            data.join("logs").join("lustrumd.log"),
            self.home.join(".claude").join("projects").join("session.jsonl"),
            self.config().join("notes.txt"),
        ];
        for file in &files {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        self.turn_off_update_check();
        fs::write(self.filter_of_app(), "{}").unwrap();
        for name in ["app-window.json", "app-window.jsonAb3dE9", "app-filter.jsonAb3dE9"] {
            fs::write(self.state().join(name), "").unwrap();
        }
        fs::create_dir_all(self.state().join("logs")).unwrap();
        fs::write(self.state().join("logs").join("lustrum-app.2026-12-31.log"), "").unwrap();
        for folder in [self.config(), self.state()] {
            fs::write(folder.join(".lustrum-Ab3dE9.new"), "").unwrap();
        }
        files.into()
    }

    pub fn skill(&self) -> PathBuf {
        skill_in(&self.home.join(".claude"))
    }

    pub fn other_skill(&self) -> PathBuf {
        skill_in(&self.other_source())
    }

    fn other_source(&self) -> PathBuf {
        self.home.join(".claude-other")
    }

    pub fn missing_source(&self) -> PathBuf {
        self.home.join(".claude-missing")
    }

    /// Besides the default one, a source with an awkward name, and one whose folder is missing.
    pub fn name_more_sources(&self) {
        fs::create_dir_all(self.other_source()).unwrap();
        let sources = [
            ("default", "~/.claude"),
            (r#"Sam's \"other\""#, "~/.claude-other"),
            ("missing", "~/.claude-missing"),
        ];
        let config: String = sources
            .iter()
            .map(|(name, path)| format!("[[source]]\nname = \"{name}\"\npath = \"{path}\"\n"))
            .collect();
        self.configure(&config);
    }

    pub fn printed_skill(&self) -> String {
        let mut client = Command::new(self.program("lustrum"));
        output_of(forget_folders(client.args(["skill", "print"])))
    }

    pub fn install_skill(&self) {
        let mut client = Command::new(self.program("lustrum"));
        output_of(forget_folders(client.args(["skill", "install", "--source", "default"])));
        assert!(self.skill().exists());
    }

    /// Somebody's own, in the folder of the source and in that of the skill.
    pub fn add_files_beside_skill(&self) -> Vec<PathBuf> {
        let source = self.home.join(".claude");
        let files = [
            source.join("settings.json"),
            source.join("skills").join("other").join("SKILL.md"),
            self.skill().with_file_name("notes.md"),
        ];
        for file in &files {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "made up").unwrap();
        }
        files.into()
    }

    pub fn agent_guide(&self) -> PathBuf {
        self.config().join("AGENTS.md")
    }

    /// Apart from those that belong to the test of PATH, and to other programs that the scripts use.
    #[track_caller]
    pub fn assert_has_no_file(&self) {
        for folder in [
            self.home.join(".local"),
            self.config(),
            self.home.join(".claude"),
            self.data_home(),
        ] {
            let files = files_in(&folder);
            assert!(files.is_empty(), "{files:?}");
        }
        assert!(!self.state().exists());
    }
}

pub struct Link {
    link: PathBuf,
    file: PathBuf,
    content: Vec<u8>,
}

impl Link {
    fn new(link: PathBuf, target: &Path, file: PathBuf) -> Self {
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(target, &link).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, &link).unwrap();
        let content = fs::read(&file).unwrap();
        Self { link, file, content }
    }

    #[track_caller]
    pub fn assert_is_as_before(&self) {
        assert!(self.link.is_symlink(), "{} isn't a link any more", self.link.display());
        assert_eq!(fs::read(&self.file).unwrap(), self.content);
    }

    pub fn delete(self, machine: &Machine) {
        fs::remove_file(self.link).unwrap();
        fs::remove_dir_all(machine.temporary.join(THEIRS)).unwrap();
    }
}

pub struct OpenApp {
    id: Pid,
}

impl OpenApp {
    #[track_caller]
    pub fn assert_is_open(&self) {
        assert!(self.is_open(), "the app was ended");
        let others = processes("lustrum-app").into_iter().filter(|(id, _)| *id != self.id);
        assert_eq!(others.count(), 0, "the app was started again");
    }

    /// Goes by the name, because a program that was deleted has no path any more on some systems.
    fn is_open(&self) -> bool {
        let mut system = System::new().unwrap();
        system.refresh_processes(ProcessesToUpdate::Some(&[self.id]), true);
        let process = system.process(self.id);
        process.is_some_and(|process| process.name().to_string_lossy().starts_with("lustrum-app"))
    }

    pub fn close(self) {
        let mut system = System::new().unwrap();
        system.refresh_processes(ProcessesToUpdate::Some(&[self.id]), true);
        assert!(system.process(self.id).unwrap().kill());
        eventually("the app has ended", || !self.is_open());
    }
}

pub struct BusyClient {
    is_done: Arc<AtomicBool>,
    connecting: Option<JoinHandle<u32>>,
}

/// Also when the test has failed, or it would start the service again and again.
impl Drop for BusyClient {
    fn drop(&mut self) {
        self.is_done.store(true, Ordering::Relaxed);
    }
}

impl BusyClient {
    pub fn stop(mut self) {
        self.is_done.store(true, Ordering::Relaxed);
        let answers = self.connecting.take().unwrap().join().unwrap();
        println!("The client connected {answers} times.");
        assert!(answers > 0);
    }
}

/// Without their workers, which are the same program.
fn services() -> Vec<(Pid, PathBuf)> {
    processes("lustrumd")
}

/// Without those that were started by another one of the same program.
fn processes(name: &str) -> Vec<(Pid, PathBuf)> {
    let mut system = System::new().unwrap();
    let wanted = ProcessRefreshKind::nothing()
        .with_exe(UpdateKind::Always)
        .without_tasks();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, wanted);
    let is_wanted = |id: Pid| {
        let process = system.process(id)?;
        let program = process.exe()?;
        is_named(program, name).then(|| program.to_owned())
    };
    system
        .processes()
        .iter()
        .filter(|(_, process)| process.parent().is_none_or(|parent| is_wanted(parent).is_none()))
        .filter_map(|(id, _)| Some((*id, is_wanted(*id)?)))
        .collect()
}

/// Linux adds a note to the path of a program that was deleted while it runs.
fn is_named(program: &Path, name: &str) -> bool {
    let file = program.with_extension("");
    let file = file.file_name().map(|file| file.to_string_lossy().into_owned());
    file.is_some_and(|file| file.trim_end_matches(" (deleted)") == name)
}

fn skill_in(source: &Path) -> PathBuf {
    source.join("skills").join("lustrum").join("SKILL.md")
}

pub fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_unstable();
    names
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let paths = names_in(folder).into_iter().map(|name| folder.join(name));
    paths
        .flat_map(|path| if path.is_dir() { files_in(&path) } else { vec![path] })
        .collect()
}
