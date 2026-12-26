use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use lustrum_protocol::ALREADY_RUNNING;

use super::{LoginStartError, Outcome, Registered, SERVICE, is_service, text_of};
use crate::platform;

const UNIT: &str = "lustrumd.service";

#[derive(Debug)]
pub struct UserUnit {
    file: PathBuf,
    /// `None` if the system was started by something else.
    systemctl: Option<OsString>,
}

impl UserUnit {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn of_user(user_folder: &Path) -> Self {
        let runs_systemd = Path::new("/run/systemd/system").is_dir();
        Self {
            file: user_folder.join(".config").join("systemd").join("user").join(UNIT),
            systemctl: runs_systemd.then(|| "systemctl".into()),
        }
    }

    /// Runs a `systemctl` in the same folder, or none if there is none.
    pub fn in_folder(folder: &Path) -> io::Result<Self> {
        let systemctl = folder.join(if cfg!(windows) { "systemctl.cmd" } else { "systemctl" });
        Ok(Self {
            file: folder.join(UNIT),
            systemctl: systemctl.exists().then(|| systemctl.into()),
        })
    }

    pub fn enable(&self, program: &Path) -> Result<Outcome, LoginStartError> {
        let Some(systemctl) = &self.systemctl else {
            return Ok(Outcome::NoSystemd);
        };
        let unit = unit(program)?;
        let last = if self.is_registered()? {
            Some(fs::read_to_string(&self.file).map_err(|error| self.failed(error))?)
        } else {
            None
        };
        fs::create_dir_all(self.file.parent().unwrap_or(&self.file))
            .and_then(|()| platform::replace_file(&self.file, &unit))
            .map_err(|error| self.failed(error))?;
        // With its path, it is also found if this shell and systemd have different configuration folders.
        let enabled = run(systemctl, &["enable".as_ref(), self.file.as_ref()]).and_then(|_| is_loaded(systemctl));
        enabled.map_err(|reason| LoginStartError::Systemd {
            registered: self.go_back_to(last.as_deref(), systemctl),
            reason,
        })?;
        Ok(Outcome::Starts)
    }

    pub fn disable(&self) -> Result<bool, LoginStartError> {
        let is_registered = self.is_registered()?;
        if is_registered {
            if let Some(systemctl) = &self.systemctl {
                disable(systemctl).map_err(|reason| LoginStartError::Systemd {
                    registered: Registered::Still,
                    reason,
                })?;
            }
            fs::remove_file(&self.file).map_err(|error| self.failed(error))?;
            if let Some(systemctl) = &self.systemctl {
                forget(systemctl);
            }
        }
        Ok(is_registered)
    }

    fn go_back_to(&self, last: Option<&str>, systemctl: &OsStr) -> Registered {
        let registered = if let Some(last) = last {
            let _ = platform::replace_file(&self.file, last);
            Registered::Still
        } else {
            let _ = disable(systemctl);
            let _ = fs::remove_file(&self.file);
            Registered::No
        };
        forget(systemctl);
        registered
    }

    pub fn is_registered(&self) -> Result<bool, LoginStartError> {
        let content = match fs::read(&self.file) {
            Ok(content) => content,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(self.failed(error)),
        };
        let content = String::from_utf8_lossy(&content);
        let mut commands = content.lines().filter_map(|line| line.strip_prefix("ExecStart="));
        let is_ours = commands.any(|command| {
            let command = command.trim_start_matches(':');
            let quoted = command.strip_prefix('"').and_then(|rest| rest.split_once('"'));
            is_service(quoted.map_or(command, |(program, _)| program))
        });
        if is_ours {
            Ok(true)
        } else {
            Err(LoginStartError::NotOurs { place: self.place() })
        }
    }

    fn place(&self) -> String {
        format!("the file {}", self.file.display())
    }

    fn failed(&self, error: io::Error) -> LoginStartError {
        LoginStartError::Place {
            place: self.place(),
            error,
        }
    }
}

/// One that finds another `lustrumd` running has succeeded, because all that matters is that one runs. It goes on if the
/// system kills its worker for the memory that it uses, and starts another.
pub fn unit(program: &Path) -> Result<String, LoginStartError> {
    let path = text_of(program)?;
    // systemd refuses to start a program with one of these in its path, however it is written.
    if path.contains(|character: char| character.is_ascii_control() || r#""'\*?["#.contains(character)) {
        return Err(LoginStartError::UnusablePath {
            program: program.to_owned(),
            reason: "systemd allows no quotes, backslashes, *, ? or [ in its path",
        });
    }
    let path = path.replace('%', "%%");
    Ok(format!(
        "[Unit]\n\
         Description=Lustrum, local analytics for Claude Code ({SERVICE})\n\
         \n\
         [Service]\n\
         Type=exec\n\
         ExecStart=\"{path}\"\n\
         SuccessExitStatus={ALREADY_RUNNING}\n\
         OOMPolicy=continue\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    ))
}

/// Without reloading, so that this only fails if nothing was changed.
fn disable(systemctl: &OsStr) -> Result<String, String> {
    run(systemctl, &["disable".as_ref(), "--no-reload".as_ref(), UNIT.as_ref()])
}

/// If this fails, systemd only remembers a unit without a file until the user logs out.
fn forget(systemctl: &OsStr) {
    let _ = run(systemctl, &["daemon-reload".as_ref()]);
}

/// A unit can be enabled even if systemd can't understand it.
fn is_loaded(systemctl: &OsStr) -> Result<(), String> {
    let state = run(
        systemctl,
        &["show".as_ref(), "--property=LoadState".as_ref(), UNIT.as_ref()],
    )?;
    if state == "LoadState=loaded" {
        Ok(())
    } else {
        Err(format!("the unit can't be loaded, {}", state))
    }
}

/// What it says, or else why it failed.
fn run(systemctl: &OsStr, arguments: &[&OsStr]) -> Result<String, String> {
    let output = Command::new(systemctl)
        .arg("--user")
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| error.to_string())?;
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if output.status.success() {
        Ok(text(&output.stdout))
    } else {
        Err(text(&output.stderr))
    }
}
