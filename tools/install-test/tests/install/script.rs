use std::{
    env,
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

use super::{checkout, releases::number};

/// Far more than a build takes.
const TIME_FOR_A_SCRIPT: Duration = Duration::from_secs(30 * 60);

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

    /// A program that still runs. The other shells can delete it.
    pub fn leaves_open_app(self) -> bool {
        self.is_powershell()
    }

    fn is_powershell(self) -> bool {
        #[cfg(windows)]
        return matches!(self, Self::PowerShell5 | Self::PowerShell7);
        #[cfg(unix)]
        return false;
    }

    /// The others only try releases, because a build takes far longer than everything else.
    pub fn building_the_checkout() -> Self {
        *Self::all().first().unwrap()
    }

    /// One for each kind of script, where nothing is left to compile.
    pub fn installing_what_is_built() -> &'static [Self] {
        #[cfg(windows)]
        return &[Self::GitBash, Self::PowerShell5];
        #[cfg(unix)]
        return Self::all();
    }

    fn file_name(self, script: Script) -> &'static str {
        match (script, self.is_powershell()) {
            (Script::Install, false) => "install.sh",
            (Script::Install, true) => "install.ps1",
            (Script::Uninstall, false) => "uninstall.sh",
            (Script::Uninstall, true) => "uninstall.ps1",
        }
    }

    fn file(self, script: Script) -> PathBuf {
        checkout::folder().join("scripts").join(self.file_name(script))
    }

    fn start(self) -> Command {
        match self {
            #[cfg(target_os = "linux")]
            Self::Bash => Command::new("/bin/bash"),
            #[cfg(target_os = "macos")]
            Self::BashOfMacos => Command::new("/bin/bash"),
            #[cfg(windows)]
            Self::GitBash => Command::new(r"C:\Program Files\Git\bin\bash.exe"),
            #[cfg(windows)]
            Self::Msys2 => {
                let mut command = Command::new(r"C:\msys64\usr\bin\bash.exe");
                command.arg("-l").envs([
                    ("MSYSTEM", "UCRT64"),
                    ("MSYS2_PATH_TYPE", "inherit"),
                    ("CHERE_INVOKING", "1"),
                ]);
                command
            }
            #[cfg(windows)]
            Self::PowerShell5 => {
                let mut command = Command::new("powershell");
                command.args(["-NoProfile", "-ExecutionPolicy", "Bypass"]);
                command
            }
            #[cfg(windows)]
            Self::PowerShell7 => {
                let mut command = Command::new("pwsh");
                command.arg("-NoProfile");
                command
            }
        }
    }

    /// What somebody types to run a script without having it as a file.
    fn piping(self, script: Script, releases: &str, options: &[String]) -> String {
        let address = format!("{releases}/latest/download/{}", self.file_name(script));
        let options = options.join(" ");
        match (self.is_powershell(), options.is_empty()) {
            (false, true) => format!("curl -fsSL {address} | bash"),
            (false, false) => format!("curl -fsSL {address} | bash -s -- {options}"),
            (true, true) => format!("irm {address} | iex"),
            (true, false) => format!("& ([scriptblock]::Create((irm {address}))) {options}"),
        }
    }

    /// Runs it as if somebody had typed it, and in PowerShell also looks for what it leaves in the session.
    fn typing(self, line: &str) -> Command {
        let mut command = self.start();
        if self.is_powershell() {
            command.args(["-Command", &LINE_IN_POWERSHELL.replace("LINE", line)]);
        } else {
            // A newer one can come first on PATH.
            let line = if cfg!(target_os = "macos") {
                line.replace("| bash", "| /bin/bash")
            } else {
                line.to_owned()
            };
            command.args(["-c", &line]);
        }
        command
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

const SESSION_IS_AS_BEFORE: &str = "The session is as it was before.";

/// Without double quotes, which would need another way to be passed on.
const LINE_IN_POWERSHELL: &str = "\
    $before = $code = $left = $LASTEXITCODE = $null; \
    $state = { \
        Get-ChildItem variable:, function: | Where-Object { -not $_.ModuleName } | ForEach-Object { $_.PSPath }; \
        Get-ChildItem env: | ForEach-Object { $_.Name + '=' + $_.Value }; \
        $ErrorActionPreference, $ProgressPreference, $PWD.Path \
    }; \
    $before = @(& $state); \
    LINE; \
    $code = $LASTEXITCODE; \
    $left = @(& $state | Where-Object { $before -notcontains $_ }); \
    try { $null = $nobody_has_set_this } catch { $left += 'strict mode' }; \
    if ($left) { 'The session has kept ' + ($left -join ', ') } else { 'The session is as it was before.' }; \
    exit $code";

enum Way {
    File(Script),
    /// Text on standard error reaches a script differently if its own session redirects it.
    #[cfg(windows)]
    FileInRedirectingSession(Script),
    Piped {
        script: Script,
        releases: String,
    },
    Typed(String),
    /// In a PowerShell script that has more to do.
    TypedInScript(String),
}

const SCRIPT_GOES_ON: &str = "The script goes on.";

pub struct Start {
    shell: Shell,
    way: Way,
    options: Vec<String>,
    variables: Vec<(String, OsString)>,
    other_data_home: PathBuf,
    /// Nobody else's, so that whatever is left there is known.
    temporary_files: PathBuf,
}

impl Start {
    pub fn new(shell: Shell, script: Script, other_data_home: PathBuf) -> Self {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let temporary_files = other_data_home
            .with_file_name("temporary files")
            .join(number.to_string());
        Self {
            temporary_files,
            shell,
            way: Way::File(script),
            options: Vec::new(),
            variables: Vec::new(),
            other_data_home,
        }
    }

    /// As it says that it can be run again, or removed.
    pub fn typed(shell: Shell, line: String, other_data_home: PathBuf) -> Self {
        Self {
            way: Way::Typed(line),
            ..Self::new(shell, Script::Install, other_data_home)
        }
    }

    /// The other shells run the script in a process of its own, which can't end the one that asks for it.
    pub fn in_script_that_goes_on(mut self) -> Self {
        if let (true, Way::Typed(line)) = (self.shell.is_powershell(), &self.way) {
            self.way = Way::TypedInScript(line.clone());
        }
        self
    }

    #[cfg(windows)]
    pub fn in_redirecting_session(mut self) -> Self {
        if let (Shell::PowerShell5, Way::File(script)) = (self.shell, &self.way) {
            self.way = Way::FileInRedirectingSession(*script);
        }
        self
    }

    /// The script comes from there too, and takes the address for GitHub's.
    pub fn piped_from(mut self, releases: String) -> Self {
        if let Way::File(script) = self.way {
            self.way = Way::Piped { script, releases };
        }
        self
    }

    fn command(&self) -> Command {
        fs::create_dir_all(&self.temporary_files).unwrap();
        let mut command = match &self.way {
            Way::File(script) => {
                let file = self.shell.file(*script);
                // As somebody runs it who trusts its first line.
                let mut command = if cfg!(target_os = "linux") {
                    Command::new(file)
                } else {
                    let mut command = self.shell.start();
                    if self.shell.is_powershell() {
                        command.arg("-File");
                    }
                    command.arg(file);
                    command
                };
                command.args(&self.options);
                command
            }
            #[cfg(windows)]
            Way::FileInRedirectingSession(script) => {
                let file = self.shell.file(*script);
                let options = self.options.join(" ");
                let line = format!("& '{}' {options} 2>&1; exit $LASTEXITCODE", file.display());
                let mut command = self.shell.start();
                command.args(["-Command", &line]);
                command
            }
            Way::Piped { script, releases } => self.shell.typing(&self.shell.piping(*script, releases, &self.options)),
            Way::Typed(line) => self.shell.typing(line),
            Way::TypedInScript(line) => {
                let file = self.temporary_files.join("goes-on.ps1");
                fs::write(&file, format!("{line}\n'{SCRIPT_GOES_ON}'\nexit $LASTEXITCODE\n")).unwrap();
                let mut command = self.shell.start();
                command.arg("-File").arg(file);
                command
            }
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        forget_cargo(&mut command);
        forget_folders(&mut command);
        command.envs(["TMPDIR", "TEMP", "TMP"].map(|name| (name, &self.temporary_files)));
        command.envs(self.variables.iter().map(|(name, value)| (name, value)));
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        command
    }

    fn check(&self, run: Run) -> Run {
        if self.shell.is_powershell() && matches!(self.way, Way::Piped { .. } | Way::Typed(_)) {
            run.assert_says(SESSION_IS_AS_BEFORE);
        }
        if matches!(self.way, Way::TypedInScript(_)) {
            run.assert_says(SCRIPT_GOES_ON);
        }
        // Cargo and the service that a script starts can have files of their own there.
        let left: Vec<_> = fs::read_dir(&self.temporary_files)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("lustrum-"))
            .collect();
        assert!(left.is_empty(), "the script has left {left:?} in the temporary folder");
        run
    }

    fn option(mut self, unix: &str, powershell: &str) -> Self {
        let name = if self.shell.is_powershell() { powershell } else { unix };
        self.options.push(name.to_owned());
        self
    }

    /// A folder with the files of a release, or an address in place of GitHub's.
    pub fn from(self, place: impl AsRef<Path>) -> Self {
        let mut start = self.option("--from", "-From");
        start.options.push(place.as_ref().to_str().unwrap().to_owned());
        start
    }

    pub fn version(self, version: &str) -> Self {
        let mut start = self.option("--version", "-Version");
        start.options.push(number(version).to_owned());
        start
    }

    pub fn building_checkout(self) -> Self {
        self.option("--from-source", "-FromSource")
    }

    pub fn deleting_data(self) -> Self {
        self.option("--delete-data", "-DeleteData")
    }

    pub fn env(mut self, name: &str, value: impl Into<OsString>) -> Self {
        self.variables.push((name.to_owned(), value.into()));
        self
    }

    pub fn with_programs_on_path(self, programs: PathBuf) -> Self {
        let folders = env::var_os("PATH").unwrap();
        let folders = env::split_paths(&folders).chain([programs]);
        self.env("PATH", env::join_paths(folders).unwrap())
    }

    /// Programs there answer in place of those of the system.
    #[cfg(unix)]
    pub fn with_first_on_path(self, folder: PathBuf) -> Self {
        let folders = env::var_os("PATH").unwrap();
        let folders = [folder].into_iter().chain(env::split_paths(&folders));
        self.env("PATH", env::join_paths(folders).unwrap())
    }

    pub fn with_other_data_home(self) -> Self {
        let folder = self.other_data_home.clone();
        self.env("XDG_DATA_HOME", folder)
    }

    /// Runs it in a terminal, where every question gets this answer.
    pub fn answer_in_terminal(self, answer: &str) -> Run {
        self.check(in_terminal(&self.command(), answer))
    }

    pub fn run(self) -> Run {
        self.check(Running::start(self.command()).wait())
    }

    /// As Ctrl+C does, which reaches everything that the terminal runs.
    #[cfg(unix)]
    pub fn interrupt_after(self, message: &str) -> Run {
        let running = Running::start(self.command());
        while !running.lines.recv().unwrap().contains(message) {}
        thread::sleep(Duration::from_secs(5));
        super::output_of(Command::new("kill").args(["-INT", "--", &format!("-{}", running.process.id())]));
        self.check(running.wait())
    }
}

fn in_terminal(command: &Command, answer: &str) -> Run {
    let size = PtySize {
        rows: 100,
        cols: 400,
        ..PtySize::default()
    };
    let terminal = native_pty_system().openpty(size).unwrap();
    let mut input = terminal.master.take_writer().unwrap();
    // Windows starts nothing in a new terminal until that has said where its cursor is.
    if cfg!(windows) {
        input.write_all(b"\x1b[1;1R").unwrap();
    }
    let mut output = terminal.master.try_clone_reader().unwrap();
    let shown = Arc::new(Mutex::new(Vec::new()));
    let reading = Arc::clone(&shown);
    thread::spawn(move || {
        let mut part = [0; 1024];
        while let Ok(count @ 1..) = output.read(&mut part) {
            reading.lock().unwrap().extend(part.iter().take(count));
        }
    });

    let mut builder = CommandBuilder::new(command.get_program());
    builder.args(command.get_args());
    builder.cwd(env::temp_dir());
    // Its own idea of the environment can differ from that of this process.
    builder.env_clear();
    for (name, value) in env::vars_os().filter(|(name, _)| !name.to_string_lossy().starts_with('=')) {
        builder.env(name, value);
    }
    for (name, value) in command.get_envs() {
        match value {
            Some(value) => builder.env(name, value),
            None => builder.env_remove(name),
        }
    }
    println!("{command:?}, in a terminal");
    let mut process = terminal.slave.spawn_command(builder).unwrap();
    drop(terminal.slave);

    let text = || String::from_utf8_lossy(&shown.lock().unwrap()).into_owned();
    let started = Instant::now();
    let mut answered = 0;
    let status = loop {
        if text().matches("[y/N]").count() > answered {
            answered += 1;
            input.write_all(format!("{answer}\r").as_bytes()).unwrap();
        }
        if let Some(status) = process.try_wait().unwrap() {
            break status;
        }
        assert!(started.elapsed() < TIME_FOR_A_SCRIPT, "{}", text());
        thread::sleep(Duration::from_millis(20));
    };
    // What it wrote last can still be on its way.
    thread::sleep(Duration::from_secs(1));
    let output = text();
    println!("{output}\nThe script has ended with {}.", status.exit_code());
    Run {
        code: i32::try_from(status.exit_code()).ok(),
        output,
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

/// What it sets for this test would make a build differ from that of a user.
pub fn forget_cargo(command: &mut Command) {
    for (name, _) in env::vars_os().filter(|(name, _)| is_set_by_cargo(name)) {
        command.env_remove(name);
    }
}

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
    /// The command that follows this text on its line.
    #[track_caller]
    pub fn command_after(&self, text: &str) -> String {
        let command = self.output.lines().find_map(|line| Some(line.split_once(text)?.1));
        command
            .unwrap_or_else(|| panic!("it never said: {text}"))
            .trim_end()
            .to_owned()
    }

    #[track_caller]
    pub fn assert_misused(&self) {
        assert_eq!(self.code, Some(2));
    }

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
    pub fn assert_says_one_of(&self, texts: &[String]) {
        let is_said = texts.iter().any(|text| self.output.contains(text));
        assert!(is_said, "it never said any of {texts:?}");
    }

    #[track_caller]
    pub fn assert_never_says(&self, text: &str) {
        assert!(!self.output.contains(text), "it said: {text}");
    }

    #[track_caller]
    pub fn assert_asked(&self, questions: usize) {
        assert_eq!(self.output.matches("[y/N]").count(), questions);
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
