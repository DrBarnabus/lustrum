use std::{fmt, io};

use duckdb::arrow::error::ArrowError;
use lustrum_model::Period;
use lustrum_store::ReadError;

use crate::analytics::MOST_YEARS;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ReplicaError {
    #[error("the analytics copy is in use by another process")]
    InUse,
    #[error("a SQLite database is where the analytics copy should be, so it has been left alone")]
    SqliteDatabase,
    #[error("the analytics copy was made from another database, or from one that has since been restored")]
    OtherHistory,
    #[error("the main database could not be read")]
    Store(#[from] ReadError),
    #[error("the main database was read as it was at another moment than the analytics copy")]
    OutOfStep,
    #[error("the analytics copy could not be read or written")]
    DuckDb(#[source] DuckDbError),
    #[error("rows could not be prepared for the analytics copy")]
    Batch(#[from] ArrowError),
    #[error("the analytics copy's files could not be opened or removed")]
    File(#[from] io::Error),
}

impl From<duckdb::Error> for ReplicaError {
    fn from(error: duckdb::Error) -> Self {
        Self::DuckDb(error.into())
    }
}

/// Leaves the copy as it was, so it can still be used, unless DuckDB itself failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum QueryError {
    #[error("there is no time zone called {0:?}")]
    UnknownTimeZone(String),
    #[error("the first date, {}, is after the last, {}", .0.first, .0.last)]
    DatesOutOfOrder(Period),
    #[error("the dates cover more than {MOST_YEARS} years")]
    PeriodTooLong,
    #[error("a date is too far in the past or future")]
    DateOutOfRange(#[from] jiff::Error),
    #[error("a group could not be found for something that was used or done")]
    GroupNotFound,
    #[error("a total is too large")]
    TotalTooLarge,
    #[error("the main database was read as it was at another moment than the analytics copy")]
    OutOfStep,
    #[error("the main database could not be read")]
    Store(#[from] ReadError),
    #[error("the analytics copy could not be queried")]
    DuckDb(#[source] DuckDbError),
}

impl From<duckdb::Error> for QueryError {
    fn from(error: duckdb::Error) -> Self {
        Self::DuckDb(error.into())
    }
}

/// A failure reported by DuckDB. Its own description can quote paths and stored values, so neither `Display` nor
/// `Debug` includes it.
#[derive(thiserror::Error)]
#[error("DuckDB reported: {kind}")]
pub struct DuckDbError {
    kind: &'static str,
    description: String,
}

const KINDS: &[&str] = &[
    "Binder Error",
    "Catalog Error",
    "Constraint Error",
    "Conversion Error",
    "Data Corruption Error",
    "Dependency Error",
    "FATAL Error",
    "INTERNAL Error",
    "IO Error",
    "Invalid Input Error",
    "Not implemented Error",
    "Out of Memory Error",
    "Out of Range Error",
    "Parser Error",
    "Permission Error",
    "Serialization Error",
    "TransactionContext Error",
];

const KINDS_THAT_CAST_DOUBT_ON_THE_FILE: &[&str] = &[
    "Data Corruption Error",
    "FATAL Error",
    "INTERNAL Error",
    "IO Error",
    "Serialization Error",
];

impl DuckDbError {
    pub(crate) fn casts_doubt_on_the_file(&self) -> bool {
        KINDS_THAT_CAST_DOUBT_ON_THE_FILE.contains(&self.kind)
    }

    /// The class of error that DuckDB names, such as `IO Error`.
    pub fn kind(&self) -> &'static str {
        self.kind
    }

    /// Only for logging at debug level.
    pub fn description_for_debug_logging(&self) -> &str {
        &self.description
    }
}

impl From<duckdb::Error> for DuckDbError {
    fn from(error: duckdb::Error) -> Self {
        let description = error.to_string();
        let kind = KINDS.iter().find(|kind| description.starts_with(*kind));
        Self {
            kind: kind.copied().unwrap_or("an unclassified error"),
            description,
        }
    }
}

impl fmt::Debug for DuckDbError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DuckDbError")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
