use std::{
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{LoginStartError, Outcome, is_service, text_of};
use crate::platform;

const LABEL: &str = "io.github.drbarnabus.lustrumd";

#[derive(Debug)]
pub struct LaunchAgent {
    file: PathBuf,
}

/// It has no `KeepAlive`, so `launchd` never starts it again, whether it was stopped or found another one running.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Agent {
    #[serde(default)]
    label: String,
    program_arguments: Vec<String>,
    #[serde(default)]
    run_at_load: bool,
    /// Without it, `launchd` limits how fast the program can compute and read, and the app waits for its answers.
    #[serde(default)]
    process_type: String,
}

impl LaunchAgent {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn of_user(user_folder: &Path) -> Self {
        Self::within(&user_folder.join("Library").join("LaunchAgents"))
    }

    pub fn in_folder(folder: &Path) -> io::Result<Self> {
        Ok(Self::within(folder))
    }

    fn within(folder: &Path) -> Self {
        Self {
            file: folder.join(format!("{LABEL}.plist")),
        }
    }

    pub fn enable(&self, program: &Path) -> Result<Outcome, LoginStartError> {
        let agent = Agent {
            label: LABEL.to_owned(),
            program_arguments: vec![text_of(program)?.to_owned()],
            run_at_load: true,
            process_type: "Interactive".to_owned(),
        };
        self.is_registered()?;
        let mut text = Vec::new();
        plist::to_writer_xml(&mut text, &agent)
            .map_err(io::Error::other)
            .and_then(|()| String::from_utf8(text).map_err(io::Error::other))
            .and_then(|text| {
                fs::create_dir_all(self.file.parent().unwrap_or(&self.file))?;
                platform::replace_file(&self.file, &text)
            })
            .map_err(|error| self.failed(error))?;
        Ok(Outcome::Starts)
    }

    /// What `launchd` has read already does nothing more until the next login.
    pub fn disable(&self) -> Result<bool, LoginStartError> {
        let is_registered = self.is_registered()?;
        if is_registered {
            fs::remove_file(&self.file).map_err(|error| self.failed(error))?;
        }
        Ok(is_registered)
    }

    pub fn is_registered(&self) -> Result<bool, LoginStartError> {
        let content = match fs::read(&self.file) {
            Ok(content) => content,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(self.failed(error)),
        };
        let agent: Option<Agent> = plist::from_bytes(&content).ok();
        let program = agent.and_then(|agent| agent.program_arguments.into_iter().next());
        if program.is_some_and(|program| is_service(&program)) {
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
