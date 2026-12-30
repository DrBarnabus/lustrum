use std::{error::Error as _, io};

use lustrum_collect::{UnreachableSource, claude_code::CollectError};
use lustrum_daemon::{ConfigError, FolderError, RequestError};
use lustrum_prices::PriceFileError;
use lustrum_protocol::ClientError;
use lustrum_query::{QueryError, ReplicaError};
use lustrum_store::{OpenError, ReadError, WriteError};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the dataset could not be generated")]
    Dataset(#[from] lustrum_dataset::Error),
    /// Its cause is left out, because that can quote the path of the database.
    #[error("{0}")]
    Open(OpenError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Write(#[from] WriteError),
    #[error(transparent)]
    Request(#[from] RequestError),
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error(transparent)]
    Copy(#[from] ReplicaError),
    #[error(transparent)]
    Query(#[from] QueryError),
    #[error(transparent)]
    Source(#[from] UnreachableSource),
    #[error("{0} files or folders of the Claude Code folder could not be read, so the import would be incomplete")]
    Unreadable(usize),
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Folder(#[from] FolderError),
    #[error("the bundled prices could not be read")]
    Prices(#[from] PriceFileError),
    #[error("a file or process could not be used")]
    Io(#[from] io::Error),
    #[error("a request or profile could not be read or written")]
    Json(#[from] serde_json::Error),
    #[error("the dates to ask for could not be worked out")]
    Dates(#[from] jiff::Error),
    #[error("the system could not be examined: {0}")]
    System(#[from] sysinfo::Error),
    #[error("Ctrl+C could not be listened for")]
    Signal(#[from] ctrlc::Error),
    #[error(
        "the service refuses records from more than a day ahead, and the dataset ends later than that. Run this after {0}"
    )]
    TooEarly(jiff::Timestamp),
    #[error("interrupted")]
    Interrupted,
    #[error("{0}")]
    Unexpected(&'static str),
}

impl From<OpenError> for Error {
    fn from(error: OpenError) -> Self {
        Self::Open(error)
    }
}

/// Keeps SQLite's code and leaves out the message, which can quote the path of the database.
impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Read(error.into())
    }
}

/// Leaves out the message as well, for the same reason.
impl From<duckdb::Error> for Error {
    fn from(error: duckdb::Error) -> Self {
        Self::Copy(error.into())
    }
}

impl From<CollectError<Self>> for Error {
    fn from(error: CollectError<Self>) -> Self {
        match error {
            CollectError::Unreachable(error) => error.into(),
            CollectError::Thread(error) => error.into(),
            CollectError::HandOver(error) => error,
        }
    }
}

impl Error {
    /// What went wrong, and then the cause of each before it.
    pub fn messages(&self) -> Vec<String> {
        let mut messages = vec![self.to_string()];
        let mut cause = self.source();
        while let Some(error) = cause {
            messages.push(error.to_string());
            cause = error.source();
        }
        messages
    }
}
