//! Asks the service, which is started if need be, and asks again for a short while if the answer may then be another.

use std::{
    thread,
    time::{Duration, Instant},
};

use lustrum_model::ServiceStatus;
use lustrum_protocol::{Client, ClientError, Service, ServiceError};

use crate::failure::Failure;

pub const PATIENCE: Duration = Duration::from_secs(5);
const TIME_BETWEEN_TRIES: Duration = Duration::from_millis(100);

pub fn ask<T>(question: impl Fn(&Client) -> Result<T, ClientError>) -> Result<T, Failure> {
    ask_for(|_| PATIENCE, question)
}

/// Like [`ask`], but how long it asks again for depends on what went wrong.
pub fn ask_for<T>(
    patience_for: impl Fn(&ClientError) -> Duration,
    question: impl Fn(&Client) -> Result<T, ClientError>,
) -> Result<T, Failure> {
    let service = Service::find()?;
    let answer = retrying(patience_for, || Ok(question(&service.connect()?)?));
    Ok(answer?)
}

pub fn status(client: &Client) -> Result<ServiceStatus, ClientError> {
    Ok(client.status()?.wait()?.value)
}

fn retrying<T>(
    patience_for: impl Fn(&ClientError) -> Duration,
    mut attempt: impl FnMut() -> Result<T, ServiceError>,
) -> Result<T, ServiceError> {
    let started = Instant::now();
    loop {
        match attempt() {
            Err(ServiceError::Client(error)) if error.is_retryable() && started.elapsed() < patience_for(&error) => {
                thread::sleep(TIME_BETWEEN_TRIES);
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use lustrum_protocol::RequestError;

    use super::*;

    fn refused(error: RequestError) -> Result<(), ServiceError> {
        Err(ClientError::Refused(error).into())
    }

    #[test]
    fn what_may_succeed_later_is_asked_again() {
        let mut tries = 0;

        let answer = retrying(
            |_| Duration::from_secs(60),
            || {
                tries += 1;
                if tries < 3 {
                    refused(RequestError::Preparing)
                } else {
                    Ok(())
                }
            },
        );

        assert!(answer.is_ok());
        assert_eq!(tries, 3);
    }

    #[test]
    fn what_cannot_succeed_later_is_not_asked_again() {
        let mut tries = 0;

        let answer = retrying(
            |_| Duration::from_secs(60),
            || {
                tries += 1;
                refused(RequestError::UnknownSource)
            },
        );

        assert!(answer.is_err());
        assert_eq!(tries, 1);
    }

    #[test]
    fn asking_again_ends() {
        let answer = retrying(|_| Duration::ZERO, || refused(RequestError::Preparing));

        assert!(matches!(
            answer,
            Err(ServiceError::Client(ClientError::Refused(RequestError::Preparing)))
        ));
    }
}
