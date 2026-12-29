use gpui_kit::SharedString;
use lustrum_format::sentence;
use lustrum_protocol::{ClientError, PROTOCOL_VERSION, RequestError, ServiceError};

/// Why something can't be shown, in words for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub what: SharedString,
    pub next_step: SharedString,
    pub is_in_log: bool,
}

impl Trouble {
    pub(super) fn with_connection(error: &ServiceError) -> Self {
        let what = match error {
            ServiceError::Client(ClientError::OtherVersion(service)) if service.protocol_version > PROTOCOL_VERSION => {
                return Self {
                    what: "Lustrum has been updated".into(),
                    next_step: "Close this window and open Lustrum again.".into(),
                    is_in_log: false,
                };
            }
            ServiceError::Client(ClientError::OtherVersion(_)) => "Lustrum's service has another version",
            _ => "Lustrum's service doesn't answer",
        };
        let next_step = match error {
            // The error itself also says where the log is, but whoever reads this only has to click.
            ServiceError::Failed { .. } => "It stopped as soon as it was started. Its log says why.".into(),
            _ => format!("{}.", sentence(&error.to_string())).into(),
        };
        Self {
            what: what.into(),
            next_step,
            is_in_log: matches!(
                error,
                ServiceError::Failed { .. } | ServiceError::NotReady | ServiceError::Unreachable
            ),
        }
    }

    pub(super) fn with_service_that_keeps_stopping() -> Self {
        Self {
            what: "Lustrum's service keeps stopping".into(),
            next_step: "It starts, but ends soon after. Its log may say why.".into(),
            is_in_log: true,
        }
    }

    pub(super) fn with_answer(error: &ClientError) -> Self {
        if matches!(error, ClientError::Refused(RequestError::UnknownSession)) {
            return Self {
                what: "There is no such session".into(),
                next_step: "Lustrum doesn't have it, or not any more.".into(),
                is_in_log: false,
            };
        }
        let why = sentence(&error.to_string());
        Self {
            what: "This can't be shown at the moment".into(),
            next_step: if error.is_retryable() {
                format!("{why}. Lustrum keeps trying.").into()
            } else {
                format!("{why}.").into()
            },
            is_in_log: false,
        }
    }
}
