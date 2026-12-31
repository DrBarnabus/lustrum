//! Looks for newer prices than the bundled ones in LiteLLM's list. This is the only thing that uses the network.

use std::{io, sync::Arc, thread, time::Duration};

use jiff::Timestamp;
use lustrum_download::DownloadError;
use lustrum_model::{Price, PriceCheck, PriceCheckProblem};
use lustrum_prices::{ListError, PriceFile, PriceFileError, Update};
use lustrum_protocol::RequestError;
use lustrum_store::WriteError;

use crate::{
    collecting::PriceChecker,
    schedule::{TIME_AFTER_FAILURE, TIME_AFTER_SUCCESS, time_left},
    server::ChangeFeed,
    status::StatusBoard,
};

pub type Downloaded = Result<Vec<u8>, DownloadError>;

/// Where the list comes from.
pub struct PriceList(Arc<dyn Fn() -> Downloaded + Send + Sync>);

impl PriceList {
    pub fn of_litellm() -> Self {
        Self(Arc::new(lustrum_prices::download))
    }

    #[cfg(test)]
    pub fn made_up(download: impl Fn() -> Downloaded + Send + Sync + 'static) -> Self {
        Self(Arc::new(download))
    }

    /// Compares the list with the downloaded prices that are `stored`, on a thread that nobody waits for, because the
    /// download can take about a minute.
    pub fn compare(
        &self,
        stored: Vec<Price>,
        tell: impl FnOnce(Result<Update, CheckError>) + Send + 'static,
    ) -> io::Result<()> {
        let download = Arc::clone(&self.0);
        let compare = move || {
            let list = download()?;
            let now = Timestamp::now().as_millisecond();
            Ok(PriceFile::bundled()?.update_downloaded(stored, &list, now)?)
        };
        thread::Builder::new()
            .name("prices".to_owned())
            .spawn(move || tell(compare()))?;
        Ok(())
    }
}

/// None of these quote anything that was downloaded.
#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    #[error("LiteLLM's price list can't be downloaded, because {0}")]
    Download(#[from] DownloadError),
    #[error(transparent)]
    List(#[from] ListError),
    #[error("the bundled prices can't be read: {0}")]
    BundledPrices(#[from] PriceFileError),
    #[error("no thread could be started: {0}")]
    Thread(#[source] io::Error),
    #[error(transparent)]
    Store(#[from] WriteError),
}

impl CheckError {
    pub fn problem(&self) -> PriceCheckProblem {
        match self {
            Self::Download(DownloadError::Unreachable) => PriceCheckProblem::Unreachable,
            Self::Download(DownloadError::NotSecure) => PriceCheckProblem::NotSecure,
            Self::Download(DownloadError::Refused(_)) => PriceCheckProblem::Refused,
            Self::Download(DownloadError::TimedOut) => PriceCheckProblem::TimedOut,
            Self::Download(DownloadError::TooLarge | DownloadError::InvalidAnswer)
            | Self::List(ListError::NotAList) => PriceCheckProblem::NotAList,
            Self::List(ListError::TooFewModels) => PriceCheckProblem::TooFewModels,
            Self::Store(_) => PriceCheckProblem::NotStored,
            Self::BundledPrices(_) | Self::Thread(_) => PriceCheckProblem::Other,
        }
    }
}

pub fn message_of(problem: PriceCheckProblem) -> &'static str {
    match problem {
        PriceCheckProblem::Unreachable => "the host of LiteLLM's price list, or the proxy, can't be reached",
        PriceCheckProblem::NotSecure => "there is no secure connection to the host of LiteLLM's price list",
        PriceCheckProblem::Refused => "the host of LiteLLM's price list doesn't give it out",
        PriceCheckProblem::TimedOut => "the download of LiteLLM's price list took too long",
        PriceCheckProblem::NotAList => "what was downloaded isn't a price list",
        PriceCheckProblem::TooFewModels => "LiteLLM's price list lacks a usable price for most Claude models",
        PriceCheckProblem::Interrupted => "lustrumd ended while it looked for newer prices",
        PriceCheckProblem::NotStored => "the newer prices could not be stored",
        PriceCheckProblem::Other => "newer prices could not be looked for",
    }
}

pub fn time_until_due(last: &PriceCheck, now: lustrum_model::Timestamp) -> Duration {
    match (last.failure, last.checked_at) {
        (Some(failure), _) => time_left(failure.at, TIME_AFTER_FAILURE, now),
        (None, Some(checked_at)) => time_left(checked_at, TIME_AFTER_SUCCESS, now),
        (None, None) => Duration::ZERO,
    }
}

/// Lets newer prices be looked for, unless they already are.
pub fn begin(status: &StatusBoard, changes: &ChangeFeed, checker: &PriceChecker) -> Result<(), RequestError> {
    if !status.note_price_check_begun(Timestamp::now().as_millisecond()) {
        return Ok(());
    }
    changes.tell_of_status(status);
    tracing::info!("a client asked for newer prices");
    if checker.check() {
        Ok(())
    } else {
        Err(RequestError::Stopping)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use lustrum_model::PriceCheckFailure;

    use super::*;

    #[test]
    fn every_problem_has_a_message_of_its_own() {
        let messages: BTreeSet<_> = PriceCheckProblem::ALL
            .iter()
            .map(|problem| message_of(*problem))
            .collect();

        assert_eq!(messages.len(), PriceCheckProblem::ALL.len());
    }

    #[test]
    fn a_check_is_due_a_day_after_a_success_and_an_hour_after_a_failure() {
        const HOUR: i64 = 60 * 60 * 1_000;
        let check = |checked_at, failed_at: Option<i64>| PriceCheck {
            checked_at,
            failure: failed_at.map(|at| PriceCheckFailure {
                at,
                problem: PriceCheckProblem::TimedOut,
            }),
            ..PriceCheck::default()
        };
        let now = 1_000 * HOUR;
        for (last, hours) in [
            (check(None, None), 0),
            (check(Some(now), None), 24),
            (check(Some(now - 23 * HOUR), None), 1),
            (check(Some(now - 24 * HOUR), None), 0),
            (check(Some(now - 500 * HOUR), None), 0),
            (check(None, Some(now)), 1),
            (check(Some(now - 2 * HOUR), Some(now)), 1),
            (check(Some(now - 2 * HOUR), Some(now - HOUR)), 0),
            (check(Some(now + 1), None), 0),
        ] {
            assert_eq!(time_until_due(&last, now), Duration::from_hours(hours), "{last:?}");
        }
        let nearly = check(Some(now - 24 * HOUR + 1), None);
        assert_eq!(time_until_due(&nearly, now), Duration::from_millis(1));
    }
}
