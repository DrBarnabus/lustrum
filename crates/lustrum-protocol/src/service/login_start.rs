use std::{
    io::ErrorKind,
    process::{Command, Stdio},
    thread,
};

use super::{ALREADY_RUNNING, Service, ServiceError, Start, TIME_BETWEEN_TRIES, is_newer_than_this_program, platform};

/// Makes `lustrumd` change the login start, as the next argument says, and end.
pub const LOGIN_START: &str = "login-start";

#[derive(Debug)]
pub struct EnabledLoginStart {
    /// For whoever asked for it.
    pub message: String,
    /// The service ran with other folders, and will use the new ones once a client has connected to it again.
    pub has_stopped_service: bool,
}

impl Service {
    /// From now on, the service starts when the user logs in, with the folders that the variables of this process lead
    /// to.
    pub fn enable_login_start(&self) -> Result<EnabledLoginStart, ServiceError> {
        self.wait_for_upgrade()?;
        let mut start = Start::default();
        start.set_time_limit();
        let mut has_stopped_service = false;
        loop {
            let message = match self.change_login_start("enable") {
                Ok(message) => message,
                Err(error) => {
                    if has_stopped_service {
                        let _ = self.connect();
                    }
                    return Err(error);
                }
            };
            if let Some(message) = message {
                return Ok(EnabledLoginStart {
                    message,
                    has_stopped_service,
                });
            }
            if !start.has_time() {
                return Err(ServiceError::Unreachable);
            }
            has_stopped_service |= self.stop_unless(is_newer_than_this_program)?;
            thread::sleep(TIME_BETWEEN_TRIES);
        }
    }

    /// The service that runs goes on. The answer is for whoever asked for it.
    pub fn disable_login_start(&self) -> Result<String, ServiceError> {
        self.wait_for_upgrade()?;
        self.change_login_start("disable")?.ok_or(ServiceError::Unreachable)
    }

    /// `None` if a service runs that uses other folders than the new ones.
    fn change_login_start(&self, change: &str) -> Result<Option<String>, ServiceError> {
        let mut command = Command::new(&self.program);
        command.args([LOGIN_START, change]).stdin(Stdio::null());
        if let Some(home) = &self.lustrum_home {
            command.env("LUSTRUM_HOME", home);
        }
        let output = platform::without_window(&mut command).output().map_err(|error| {
            let program = self.program.clone();
            match error.kind() {
                ErrorKind::NotFound => ServiceError::Missing(program),
                _ => ServiceError::NotStarted { program, error },
            }
        })?;
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim_end().to_owned();
        match output.status.code() {
            Some(0) => Ok(Some(text(&output.stdout))),
            Some(code) if code == i32::from(ALREADY_RUNNING) => Ok(None),
            _ => {
                let reason = text(&output.stderr);
                Err(ServiceError::LoginStart(if reason.is_empty() {
                    format!(
                        "lustrumd couldn't change the login start, and only said {}",
                        output.status
                    )
                } else {
                    reason
                }))
            }
        }
    }
}
