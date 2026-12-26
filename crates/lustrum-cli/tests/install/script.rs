use std::{
    env,
    ffi::OsString,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
};

use super::checkout;

#[derive(Debug, Clone, Copy)]
pub enum Shell {
    #[cfg(target_os = "linux")]
    Bash,
    /// Named by its path, because a newer one can come first on PATH.
    #[cfg(target_os = "macos")]
    BashOfMacos,
    #[cfg(windows)]
    GitBash,
    #[cfg(windows)]
    Msys2,
    #[cfg(windows)]
    PowerShell5,
    #[cfg(windows)]
    PowerShell7,
}

#[derive(Debug, Clone, Copy)]
pub enum Script {
    Install,
    Uninstall,
}

impl Shell {
    pub fn all() -> &'static [Self] {
        #[cfg(target_os = "linux")]
        return &[Self::Bash];
        #[cfg(target_os = "macos")]
        return &[Self::BashOfMacos];
        #[cfg(windows)]
        return &[Self::GitBash, Self::Msys2, Self::PowerShell5, Self::PowerShell7];
    }

    fn is_powershell(self) -> bool {
        #[cfg(windows)]
        return matches!(self, Self::PowerShell5 | Self::PowerShell7);
        #[cfg(unix)]
        return false;
    }

    fn file(self, script: Script) -> PathBuf {
        let name = match script {
            Script::Install => "install",
            Script::Uninstall => "uninstall",
        };
        let extension = if self.is_powershell() { "ps1" } else { "sh" };
        checkout::folder().join("scripts").join(name).with_extension(extension)
    }

    fn command(self, script: Script) -> Command {
        let script = self.file(script);
        match self {
            #[cfg(target_os = "linux")]
            Self::Bash => Command::new(script),
            #[cfg(target_os = "macos")]
            Self::BashOfMacos => started_by("/bin/bash", &[], script),
            #[cfg(windows)]
            Self::GitBash => started_by(r"C:\Program Files\Git\bin\bash.exe", &[], script),
            #[cfg(windows)]
            Self::Msys2 => {
                let mut command = started_by(r"C:\msys64\usr\bin\bash.exe", &["-l"], script);
                command.envs([
                    ("MSYSTEM", "UCRT64"),
                    ("MSYS2_PATH_TYPE", "inherit"),
                    ("CHERE_INVOKING", "1"),
                ]);
                command
            }
            #[cfg(windows)]
            Self::PowerShell5 => started_by(
                "powershell",
                &["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"],
                script,
            ),
            #[cfg(windows)]
            Self::PowerShell7 => started_by("pwsh", &["-NoProfile", "-File"], script),
        }
    }

    /// How a script for this shell writes a path.
    pub fn spelling_of(self, path: &Path) -> String {
        let path = path.display().to_string();
        match path.split_once(':') {
            Some((drive, rest)) if !self.is_powershell() => {
                format!("/{}{}", drive.to_ascii_lowercase(), rest.replace('\\', "/"))
            }
            _ => path,
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn started_by(shell: &str, options: &[&str], script: PathBuf) -> Command {
    let mut command = Command::new(shell);
    command.args(options).arg(script);
    command
}

pub struct Start {
    shell: Shell,
    command: Command,
    last_argument: Option<&'static str>,
    other_data_home: PathBuf,
}

impl Start {
    pub fn new(shell: Shell, script: Script, other_data_home: PathBuf) -> Self {
        Self::of(shell, shell.command(script), other_data_home)
    }

    /// Text on standard error reaches a script differently if its own session redirects it.
    #[cfg(windows)]
    pub fn in_redirecting_session(self, script: Script) -> Self {
        if !matches!(self.shell, Shell::PowerShell5) {
            return self;
        }
        let call = format!("& '{}'", self.shell.file(script).display());
        let options = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"];
        let command = started_by("powershell", &options, call.into());
        let mut start = Self::of(self.shell, command, self.other_data_home);
        for (name, value) in self.command.get_envs() {
            match value {
                Some(value) => start.command.env(name, value),
                None => start.command.env_remove(name),
            };
        }
        start.last_argument = Some("2>&1; exit $LASTEXITCODE");
        start
    }

    fn of(shell: Shell, mut command: Command, other_data_home: PathBuf) -> Self {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, _) in env::vars_os() {
            if is_set_by_cargo(&name) {
                command.env_remove(name);
            }
        }
        forget_folders(&mut command);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        Self {
            shell,
            command,
            last_argument: None,
            other_data_home,
        }
    }

    pub fn env(mut self, name: &str, value: impl Into<OsString>) -> Self {
        self.command.env(name, value.into());
        self
    }

    pub fn deleting_data(mut self) -> Self {
        let is_powershell = self.shell.is_powershell();
        self.command
            .arg(if is_powershell { "-DeleteData" } else { "--delete-data" });
        self
    }

    pub fn with_programs_on_path(self, programs: PathBuf) -> Self {
        let folders = env::var_os("PATH").unwrap();
        let folders = env::split_paths(&folders).chain([programs]);
        self.env("PATH", env::join_paths(folders).unwrap())
    }

    pub fn with_other_data_home(self) -> Self {
        let folder = self.other_data_home.clone();
        self.env("XDG_DATA_HOME", folder)
    }

    pub fn run(mut self) -> Run {
        self.command.args(self.last_argument);
        Running::start(self.command).wait()
    }

    /// As Ctrl+C does, which reaches everything that the terminal runs.
    #[cfg(unix)]
    pub fn interrupt_after(self, message: &str) -> Run {
        let running = Running::start(self.command);
        while !running.lines.recv().unwrap().contains(message) {}
        thread::sleep(std::time::Duration::from_secs(5));
        super::output_of(Command::new("kill").args(["-INT", "--", &format!("-{}", running.process.id())]));
        running.wait()
    }
}

/// The machine can have its own idea of where the files of a user belong.
pub fn forget_folders(command: &mut Command) -> &mut Command {
    for name in [
        "LUSTRUM_HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "CLAUDE_CONFIG_DIR",
        "ZDOTDIR",
    ] {
        command.env_remove(name);
    }
    command
}

/// These would make the build of a script differ from that of a user.
fn is_set_by_cargo(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    let is_of_user = ["CARGO_HOME", "CARGO_TERM_COLOR"].contains(&&*name);
    name == "RUSTUP_TOOLCHAIN" || (name.starts_with("CARGO") && !is_of_user)
}

struct Running {
    process: Child,
    #[cfg_attr(windows, allow(dead_code, reason = "only the test of an interruption reads them"))]
    lines: mpsc::Receiver<String>,
    readers: [JoinHandle<String>; 2],
}

impl Running {
    fn start(mut command: Command) -> Self {
        println!("{command:?}");
        let mut process = command.spawn().unwrap();
        let (sender, lines) = mpsc::channel();
        let readers = [
            read(process.stdout.take().unwrap(), sender.clone()),
            read(process.stderr.take().unwrap(), sender),
        ];
        Self {
            process,
            lines,
            readers,
        }
    }

    fn wait(mut self) -> Run {
        let output = self.readers.map(|reader| reader.join().unwrap()).concat();
        let code = self.process.wait().unwrap().code();
        println!("The script has ended with {code:?}.");
        Run { code, output }
    }
}

/// Shows every line at once, so that the log of a run that hangs says where.
fn read(from: impl Read + Send + 'static, lines: Sender<String>) -> JoinHandle<String> {
    thread::spawn(move || {
        let mut all = String::new();
        for line in BufReader::new(from).split(b'\n') {
            let line = String::from_utf8_lossy(&line.unwrap()).into_owned();
            println!("  | {}", line.trim_end());
            all.push_str(&line);
            all.push('\n');
            let _ = lines.send(line);
        }
        all
    })
}

pub struct Run {
    pub code: Option<i32>,
    output: String,
}

impl Run {
    #[track_caller]
    pub fn assert_succeeded(&self) {
        assert_eq!(self.code, Some(0));
    }

    #[track_caller]
    pub fn assert_failed(&self) {
        assert_eq!(self.code, Some(1));
    }

    #[track_caller]
    pub fn assert_says(&self, text: &str) {
        assert!(self.output.contains(text), "it never said: {text}");
    }

    #[track_caller]
    pub fn assert_never_says(&self, text: &str) {
        assert!(!self.output.contains(text), "it said: {text}");
    }

    #[track_caller]
    pub fn assert_names_folder(&self, what: &str, folder: &str) {
        self.assert_has_line(&format!("{what}: {folder}"));
    }

    /// Compares only ASCII, because Windows PowerShell writes other characters in the code page of the machine.
    #[track_caller]
    pub fn assert_has_line(&self, line: &str) {
        let ascii = |text: &str| text.chars().filter(char::is_ascii).collect::<String>();
        let expected = ascii(line);
        assert!(
            ascii(&self.output).lines().any(|line| line.trim() == expected),
            "it never said: {expected}"
        );
    }
}
