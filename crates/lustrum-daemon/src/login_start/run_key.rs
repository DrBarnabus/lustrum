use std::{
    ffi::OsString,
    io::{self, ErrorKind},
    path::Path,
};

use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_SET_VALUE},
    types::FromRegValue,
};

use super::{LoginStartError, Outcome, is_service};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Written by Windows' settings and the task manager.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = "Lustrum";
/// Windows ignores commands that are longer.
const MOST_CHARACTERS: usize = 260;

#[derive(Debug)]
pub struct RunKey {
    user: RegKey,
}

impl RunKey {
    pub fn of_user(_user_folder: &Path) -> Self {
        Self {
            user: RegKey::predef(HKEY_CURRENT_USER),
        }
    }

    /// Uses a registry of its own, in a file.
    pub fn in_folder(folder: &Path) -> io::Result<Self> {
        let user = RegKey::load_app_key(folder.join("registry"), false)?;
        Ok(Self { user })
    }

    pub fn enable(&self, program: &Path) -> Result<Outcome, LoginStartError> {
        let mut command = OsString::from("\"");
        command.push(program);
        command.push("\"");
        if command.to_string_lossy().encode_utf16().count() > MOST_CHARACTERS {
            return Err(LoginStartError::UnusablePath {
                program: program.to_owned(),
                reason: "its path is too long for Windows to start it",
            });
        }
        self.is_registered()?;
        let is_turned_off = self
            .user
            .create_subkey(RUN)
            .and_then(|(run, _)| run.set_value(NAME, &command))
            .and_then(|()| self.is_turned_off())
            .map_err(failed)?;
        Ok(if is_turned_off {
            Outcome::TurnedOff
        } else {
            Outcome::Starts
        })
    }

    pub fn disable(&self) -> Result<bool, LoginStartError> {
        let is_registered = self.is_registered()?;
        if is_registered {
            self.user
                .open_subkey_with_flags(RUN, KEY_SET_VALUE)
                .and_then(|run| run.delete_value(NAME))
                .map_err(failed)?;
        }
        Ok(is_registered)
    }

    pub fn is_registered(&self) -> Result<bool, LoginStartError> {
        let value = match self.user.open_subkey(RUN).and_then(|run| run.get_raw_value(NAME)) {
            Ok(value) => value,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(failed(error)),
        };
        let command = String::from_reg_value(&value).unwrap_or_default();
        let quoted = command.strip_prefix('"').and_then(|rest| rest.split_once('"'));
        let program = quoted.map_or(command.as_str(), |(program, _)| program);
        if is_service(program) {
            Ok(true)
        } else {
            Err(LoginStartError::NotOurs { place: place() })
        }
    }

    /// The first byte is even as long as the entry is turned on. There is none until somebody has changed it.
    fn is_turned_off(&self) -> io::Result<bool> {
        match self.user.open_subkey(APPROVED).and_then(|key| key.get_raw_value(NAME)) {
            Ok(value) => Ok(value.bytes.first().is_some_and(|state| state % 2 == 1)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }
}

fn place() -> String {
    format!(r"the entry {NAME} in the registry key HKEY_CURRENT_USER\{RUN}")
}

fn failed(error: io::Error) -> LoginStartError {
    LoginStartError::Place { place: place(), error }
}

#[cfg(test)]
mod tests {
    use std::ptr;

    use super::*;

    #[test]
    fn a_registry_that_cannot_be_read_is_not_taken_for_one_without_an_entry() {
        // No key has this handle, so nothing can be read or changed.
        let unreadable = RunKey {
            user: RegKey::predef(ptr::null_mut()),
        };

        let error = unreadable.is_registered().unwrap_err();

        assert!(matches!(error, LoginStartError::Place { .. }), "{error}");
        let key = r"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run";
        assert!(error.to_string().contains(key), "{error}");
        assert!(unreadable.is_turned_off().is_err());
    }
}
