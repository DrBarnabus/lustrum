//! Lets the system start `lustrumd` when the user logs in.

#[cfg(any(target_os = "macos", test))]
mod launch_agent;
#[cfg(windows)]
mod run_key;
#[cfg(any(target_os = "linux", test))]
mod systemd;
#[cfg(test)]
mod tests;

use std::{
    env,
    fmt::{self, Write as _},
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Subcommand, ValueEnum};
use lustrum_protocol::{ALREADY_RUNNING, Home, LOGIN_START};

use crate::{
    Environment, FolderError,
    folder::{Folders, NewFolders},
};
#[cfg(target_os = "macos")]
use launch_agent::LaunchAgent as Place;
#[cfg(windows)]
use run_key::RunKey as Place;
#[cfg(target_os = "linux")]
use systemd::UserUnit as Place;

const SERVICE: &str = "lustrumd";

/// These quote paths, so they are for whoever runs the command and not for a log.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LoginStartError {
    #[error(transparent)]
    Folder(#[from] FolderError),
    #[error("lustrumd could not find its own executable: {0}")]
    Executable(#[source] io::Error),
    #[error(
        "a copy of Lustrum that uses LUSTRUM_HOME can't be started when you log in, so nothing was changed. For an \
         installed Lustrum, run this again without LUSTRUM_HOME"
    )]
    SeparateCopy,
    #[error(
        "{place} belongs to something other than Lustrum, so nothing was changed. Remove it first if you don't need it"
    )]
    NotOurs { place: String },
    #[error("{place} can't be read or changed: {error}")]
    Place {
        place: String,
        #[source]
        error: io::Error,
    },
    #[error(
        "lustrumd can't be started when you log in from {}, because {reason}. Move Lustrum to another folder",
        program.display()
    )]
    UnusablePath { program: PathBuf, reason: &'static str },
    #[error(
        "systemd didn't accept the change, so {registered}. Try again in a session that you logged in to yourself, and \
         not through su or sudo. The reason was: {reason}"
    )]
    Systemd { registered: Registered, reason: String },
    #[error("the folders of this shell can't be saved, so nothing uses them, and {registered}: {error}")]
    NotSaved {
        registered: Registered,
        #[source]
        error: FolderError,
    },
}

/// What a change that failed has left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Registered {
    No,
    Still,
}

impl fmt::Display for Registered {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::No => "Lustrum isn't registered to start when you log in, and only starts when you use it",
            Self::Still => "Lustrum is still registered to start when you log in, as it was before",
        })
    }
}

/// What the system makes of a registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Starts,
    /// The user has turned it off in the system's own settings, which is left as it is.
    #[cfg_attr(not(windows), allow(dead_code))]
    TurnedOff,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    NoSystemd,
}

/// Where the system looks for what it starts when the user logs in.
#[derive(Debug)]
pub struct Registration(Place);

impl Registration {
    /// The real one. Only an installed copy may have it, so a development build and `LUSTRUM_HOME` never do.
    pub fn of_user(home: &Home) -> Result<Self, LoginStartError> {
        if cfg!(debug_assertions) || home.lustrum.is_some() {
            return Err(LoginStartError::SeparateCopy);
        }
        let user = home.user_folder().map_err(FolderError::from)?;
        Ok(Self(Place::of_user(user)))
    }

    /// One for tests, which the system knows nothing of.
    pub fn in_folder(folder: &Path) -> io::Result<Self> {
        Place::in_folder(folder).map(Self)
    }
}

/// How a client changes the login start. The program must parse this and run it.
#[derive(Debug, Clone, Copy, Subcommand)]
pub enum LoginStartMode {
    #[command(name = LOGIN_START, hide = true)]
    LoginStart { change: Change },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Change {
    Enable,
    Disable,
}

impl LoginStartMode {
    /// Says on standard output what has happened, or on standard error why nothing has.
    pub fn run(self, registration: impl FnOnce(&Home) -> Result<Registration, LoginStartError>) -> ExitCode {
        let Self::LoginStart { change } = self;
        let result = Environment::read()
            .map_err(LoginStartError::from)
            .and_then(|environment| {
                let Registration(place) = registration(&environment.home)?;
                match change {
                    Change::Enable => enable(&place, &environment),
                    Change::Disable => disable(&place),
                }
            });
        match result {
            Ok(message) => {
                let _ = writeln!(io::stdout(), "{message}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                let _ = writeln!(io::stderr(), "{error}");
                match error {
                    LoginStartError::Folder(FolderError::AlreadyRunning) => ALREADY_RUNNING.into(),
                    _ => ExitCode::FAILURE,
                }
            }
        }
    }
}

fn enable(place: &Place, environment: &Environment) -> Result<String, LoginStartError> {
    let program = env::current_exe().map_err(LoginStartError::Executable)?;
    let new = NewFolders::of(environment)?;
    let is_new = !place.is_registered()?;
    let outcome = place.enable(dunce::simplified(&program))?;
    if let Err(error) = new.save() {
        let registered = if is_new && place.disable().is_ok() {
            Registered::No
        } else {
            Registered::Still
        };
        return Err(LoginStartError::NotSaved { registered, error });
    }
    Ok(enabled(outcome, &new.folders, new.last.as_ref()))
}

fn enabled(outcome: Outcome, folders: &Folders, last: Option<&Folders>) -> String {
    let mut message = String::from(match outcome {
        Outcome::Starts => "Lustrum starts when you log in.",
        Outcome::TurnedOff => {
            "Lustrum would start when you log in, but it is turned off in Windows' settings. To turn it on, go to \
             Settings > Apps > Startup. Until then, it only starts when you use it."
        }
        Outcome::NoSystemd => {
            "Lustrum can't start when you log in, because this system doesn't run systemd. It only starts when you \
             use it. Do so every week or two, because Claude Code deletes old sessions, and Lustrum can't collect \
             them after that."
        }
    });
    let Folders {
        config,
        data,
        default_source,
    } = folders;
    let _ = write!(
        message,
        "\nIt uses these folders:\n  Configuration: {}\n  Database and logs: {}\n  Claude Code: {}",
        config.display(),
        data.path().display(),
        default_source.display()
    );
    if let Some(last) = last.filter(|last| last.data != *data && last.data.database().exists()) {
        let _ = write!(
            message,
            "\nThe database that it used until now is still in {}, but it is no longer used.",
            last.data.path().display()
        );
    }
    message
}

fn disable(place: &Place) -> Result<String, LoginStartError> {
    let message = if place.disable()? {
        "Lustrum no longer starts when you log in. It still starts when you use it."
    } else {
        "Lustrum wasn't set to start when you log in, so nothing was changed."
    };
    Ok(message.to_owned())
}

/// Whether this is a `lustrumd`, wherever it is. An entry that starts anything else isn't Lustrum's.
fn is_service(program: &str) -> bool {
    Path::new(program)
        .file_stem()
        .is_some_and(|name| name.eq_ignore_ascii_case(SERVICE))
}

/// Text that systems can store. All of them store text and not bytes.
#[cfg(any(unix, test))]
fn text_of(program: &Path) -> Result<&str, LoginStartError> {
    program.to_str().ok_or_else(|| LoginStartError::UnusablePath {
        program: program.to_owned(),
        reason: "its path isn't valid Unicode",
    })
}
