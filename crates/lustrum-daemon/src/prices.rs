//! Looks for newer prices than the bundled ones in LiteLLM's list. This is the only thing that uses the network.

use std::{io, sync::Arc, thread};

use jiff::Timestamp;
use lustrum_model::{Price, PriceCheckProblem};
use lustrum_prices::{DownloadError, ListError, PriceFile, PriceFileError, Update};
use lustrum_protocol::RequestError;
use lustrum_store::WriteError;

use crate::{collecting::PriceChecker, server::ChangeFeed, status::StatusBoard};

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
    #[error(transparent)]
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
