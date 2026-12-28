//! Why a command couldn't be carried out, and what to do about it.

use std::{
    io::{self, Write},
    process::ExitCode,
};

use lustrum_protocol::{ClientError, RequestError, ServiceError, connection::ConnectError};

use crate::output;

const UNEXPECTED: u8 = 1;
const INVALID_ARGUMENTS: u8 = 2;
const UNREACHABLE: u8 = 3;
const NOT_FOUND: u8 = 4;

const SANDBOX: &str = "If this runs in a sandbox, it may be blocking the service. Exclude lustrum from it.";

#[derive(Debug)]
pub struct Failure {
    code: u8,
    message: String,
    next_step: Option<String>,
    is_unknown_session: bool,
}

impl Failure {
    pub fn unexpected(message: impl Into<String>, next_step: impl Into<String>) -> Self {
        Self::new(UNEXPECTED, message.into(), Some(next_step.into()))
    }

    pub fn not_found(message: impl Into<String>, next_step: impl Into<String>) -> Self {
        Self::new(NOT_FOUND, message.into(), Some(next_step.into()))
    }

    pub fn invalid(message: impl Into<String>, next_step: impl Into<String>) -> Self {
        Self::new(INVALID_ARGUMENTS, message.into(), Some(next_step.into()))
    }

    /// `configured` are the sources that there are.
    pub fn unknown_sources(names: &[String], configured: &[String]) -> Self {
        let next_step = if configured.is_empty() {
            "No source is configured. `lustrum status` shows the folders.".to_owned()
        } else {
            format!("The sources are: {}", configured.join(", "))
        };
        Self::not_found(format!("there is no source named {}", names.join(" or ")), next_step)
    }

    fn new(code: u8, message: String, next_step: Option<String>) -> Self {
        Self {
            code,
            message,
            next_step,
            is_unknown_session: false,
        }
    }

    /// Replaces the next step if there is no such session.
    pub fn with_next_step_if_unknown_session(mut self, next_step: impl Into<String>) -> Self {
        if self.is_unknown_session {
            self.next_step = Some(next_step.into());
        }
        self
    }

    pub fn report(&self) -> ExitCode {
        let _ = write!(io::stderr(), "{}", self.text());
        self.code.into()
    }

    fn text(&self) -> String {
        let mut text = format!("error: {}\n", output::one_line(&self.message));
        if let Some(next_step) = &self.next_step {
            text.push_str(&output::one_line(next_step));
            text.push('\n');
        }
        text
    }
}

impl From<ServiceError> for Failure {
    fn from(error: ServiceError) -> Self {
        match error {
            ServiceError::Client(error) => error.into(),
            ServiceError::LoginStart(_) => Self::new(UNEXPECTED, error.to_string(), None),
            ServiceError::Unreachable | ServiceError::NotReady | ServiceError::NotStarted { .. } => {
                Self::new(UNREACHABLE, error.to_string(), Some(SANDBOX.to_owned()))
            }
            _ => Self::new(UNREACHABLE, error.to_string(), None),
        }
    }
}

impl From<ClientError> for Failure {
    fn from(error: ClientError) -> Self {
        let message = error.to_string();
        let is_unknown_session = matches!(error, ClientError::Refused(RequestError::UnknownSession));
        let (code, next_step) = match error {
            // One of these explains the sandbox itself, and the other has another cause.
            ClientError::Connect(ConnectError::Denied | ConnectError::OtherUser) => (UNREACHABLE, None),
            ClientError::Connect(_) => (UNREACHABLE, Some(SANDBOX)),
            ClientError::OtherVersion(_) | ClientError::Disconnected | ClientError::TimedOut => (UNREACHABLE, None),
            ClientError::Refused(error) => of_refusal(error),
            _ => (UNEXPECTED, Some("Run `lustrum service restart`, and try again.")),
        };
        Self {
            is_unknown_session,
            ..Self::new(code, message, next_step.map(str::to_owned))
        }
    }
}

fn of_refusal(error: RequestError) -> (u8, Option<&'static str>) {
    match error {
        RequestError::UnknownSource => (NOT_FOUND, Some("`lustrum status` lists the sources.")),
        RequestError::UnknownSession => (NOT_FOUND, Some("Check the session ID, and `lustrum status`.")),
        RequestError::SessionNotReadYet => (
            NOT_FOUND,
            Some("A source is still being read or is out of reach, which `lustrum status` shows. Try again later."),
        ),
        RequestError::UnknownTimeZone => (
            INVALID_ARGUMENTS,
            Some("Set TZ to a name that the service knows, such as Europe/London."),
        ),
        RequestError::DatesOutOfOrder | RequestError::PeriodTooLong | RequestError::DateOutOfRange => {
            (INVALID_ARGUMENTS, Some("Choose other dates."))
        }
        RequestError::Stopping => (UNREACHABLE, Some("Try again in a moment.")),
        _ => (UNEXPECTED, Some("Try again. `lustrum status` shows what is wrong.")),
    }
}

#[cfg(test)]
mod tests {
    use std::{io, path::PathBuf};

    use lustrum_protocol::{Hello, HomeError};

    use super::*;

    fn refused(error: RequestError) -> ServiceError {
        ClientError::Refused(error).into()
    }

    fn not_connected(error: ConnectError) -> ServiceError {
        ClientError::Connect(error).into()
    }

    fn denied() -> io::Error {
        io::ErrorKind::PermissionDenied.into()
    }

    #[test]
    fn what_an_error_names_cannot_change_what_the_terminal_shows() {
        let failure = Failure::not_found("no source named a\u{1b}[2J\u{202e}", "The sources are: b\nc");

        assert_eq!(failure.text(), "error: no source named a [2J\nThe sources are: b c\n");
    }

    #[test]
    fn only_a_session_that_there_is_none_of_gets_the_next_step_for_one() {
        let next_step = |error| {
            let failure = Failure::from(refused(error)).with_next_step_if_unknown_session("It is this one.");
            failure.next_step.unwrap()
        };

        assert_eq!(next_step(RequestError::UnknownSession), "It is this one.");
        let not_read_yet = next_step(RequestError::SessionNotReadYet);
        assert!(
            not_read_yet.starts_with("A source is still being read"),
            "{not_read_yet}"
        );
    }

    #[test]
    fn each_kind_of_error_has_its_exit_code() {
        let program = PathBuf::from("lustrumd");
        for (error, code) in [
            (ServiceError::Home(HomeError::NotSet), 3),
            (ServiceError::OwnFolderUnknown(denied()), 3),
            (ServiceError::Missing(program.clone()), 3),
            (
                ServiceError::NotStarted {
                    program,
                    error: denied(),
                },
                3,
            ),
            (
                ServiceError::Failed {
                    logs: PathBuf::from("logs"),
                },
                3,
            ),
            (ServiceError::NotReady, 3),
            (ServiceError::Unreachable, 3),
            (
                ServiceError::Upgrading {
                    marker: PathBuf::from("marker"),
                },
                3,
            ),
            (ServiceError::LoginStart("refused".to_owned()), 1),
            (not_connected(ConnectError::NotRunning), 3),
            (not_connected(ConnectError::Busy), 3),
            (not_connected(ConnectError::Denied), 3),
            (not_connected(ConnectError::OtherUser), 3),
            (not_connected(ConnectError::Io(denied())), 3),
            (ClientError::OtherVersion(Hello::own()).into(), 3),
            (ClientError::Disconnected.into(), 3),
            (ClientError::TimedOut.into(), 3),
            (ClientError::InvalidAnswer.into(), 1),
            (refused(RequestError::UnknownSource), 4),
            (refused(RequestError::UnknownSession), 4),
            (refused(RequestError::SessionNotReadYet), 4),
            (refused(RequestError::UnknownTimeZone), 2),
            (refused(RequestError::DatesOutOfOrder), 2),
            (refused(RequestError::PeriodTooLong), 2),
            (refused(RequestError::DateOutOfRange), 2),
            (refused(RequestError::Stopping), 3),
            (refused(RequestError::Superseded), 1),
            (refused(RequestError::NotUnderstood), 1),
            (refused(RequestError::RequestTooLarge), 1),
            (refused(RequestError::Preparing), 1),
            (refused(RequestError::TimedOut), 1),
            (refused(RequestError::AnalyticsFailed), 1),
            (refused(RequestError::AnalyticsBlocked), 1),
            (refused(RequestError::AnswerTooLarge), 1),
            (refused(RequestError::GroupNotFound), 1),
            (refused(RequestError::TotalTooLarge), 1),
            (refused(RequestError::DatabaseFailed), 1),
            (refused(RequestError::OutOfThreads), 1),
        ] {
            let shown = error.to_string();
            assert_eq!(Failure::from(error).code, code, "{shown}");
        }
    }

    #[test]
    fn a_sandbox_is_named_once_and_only_if_it_may_be_the_cause() {
        for (error, mentions) in [
            (not_connected(ConnectError::NotRunning), 1),
            (ServiceError::Unreachable, 1),
            (not_connected(ConnectError::Denied), 1),
            (not_connected(ConnectError::OtherUser), 0),
        ] {
            let failure = Failure::from(error);
            let text = format!("{} {}", failure.message, failure.next_step.unwrap_or_default());

            assert_eq!(text.matches("in a sandbox").count(), mentions, "{text}");
        }
    }
}
