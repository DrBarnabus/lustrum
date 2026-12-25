use rusqlite::ErrorCode;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    #[error("the file is a database that doesn't belong to Lustrum")]
    NotLustrum,
    #[error("the database has schema version {found}, but this version of Lustrum only supports up to {supported}")]
    NewerSchema { found: u32, supported: u32 },
    #[error("the database has schema version {found} and must be migrated to {supported} before it can be read")]
    OlderSchema { found: u32, supported: u32 },
    #[error("the database can't use write-ahead logging where it is stored")]
    WriteAheadLogUnavailable,
    #[error("the database could not be opened")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the database could not be migrated")]
    Migration(#[source] rusqlite_migration::Error),
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    #[error("the source isn't registered")]
    UnknownSource,
    #[error("the source item has never been stored")]
    UnknownSourceItem,
    #[error("a subagent's thread has no ID")]
    MissingThreadId,
    #[error("a number is too large to store")]
    NumberTooLarge,
    #[error("a stored value isn't of the expected type")]
    UnexpectedValue,
    #[error("the database could not be read or written")]
    Sqlite(#[source] rusqlite::ffi::Error),
}

impl WriteError {
    /// Whether the database is damaged, so that nothing more may be written to it.
    pub fn is_corruption(&self) -> bool {
        matches!(self, Self::Sqlite(error) if matches!(error.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase))
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReadError {
    #[error("the database has schema version {found}, but this version of Lustrum only supports up to {supported}")]
    NewerSchema { found: u32, supported: u32 },
    #[error("the database has schema version {found} and must be migrated to {supported} before it can be read")]
    OlderSchema { found: u32, supported: u32 },
    #[error("a stored value isn't of the expected type")]
    UnexpectedValue,
    #[error("the database could not be read")]
    Sqlite(#[source] rusqlite::ffi::Error),
}

impl From<rusqlite::Error> for ReadError {
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::SqliteFailure(error, _) | rusqlite::Error::SqlInputError { error, .. } => {
                Self::Sqlite(error)
            }
            _ => Self::UnexpectedValue,
        }
    }
}

impl From<rusqlite::Error> for WriteError {
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::SqliteFailure(error, _) | rusqlite::Error::SqlInputError { error, .. } => {
                Self::Sqlite(error)
            }
            _ => Self::UnexpectedValue,
        }
    }
}
