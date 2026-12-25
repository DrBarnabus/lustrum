use std::io;

use lustrum_daemon::RequestError;
use lustrum_query::{QueryError, ReplicaError};
use lustrum_store::{OpenError, ReadError, WriteError};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the dataset could not be generated")]
    Dataset(#[from] lustrum_dataset::Error),
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Write(#[from] WriteError),
    #[error(transparent)]
    Request(#[from] RequestError),
    #[error(transparent)]
    Copy(#[from] ReplicaError),
    #[error(transparent)]
    Query(#[from] QueryError),
    #[error("a file or process could not be used")]
    Io(#[from] io::Error),
    #[error("a request or profile could not be read or written")]
    Json(#[from] serde_json::Error),
    #[error("the dates to ask for could not be worked out")]
    Dates(#[from] jiff::Error),
    #[error("the system could not be examined: {0}")]
    System(#[from] sysinfo::Error),
    #[error("{0}")]
    Unexpected(&'static str),
}
