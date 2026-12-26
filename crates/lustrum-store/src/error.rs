use lustrum_model::StoringFailureReason;
use rusqlite::{ErrorCode, ffi};
use rusqlite_migration::Error as MigrationError;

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
    #[error("the database is damaged. The file is kept, because its history can't be collected again: {0}")]
    Damaged(#[source] ffi::Error),
    #[error("the database could not be opened: {}", reason(.0))]
    Sqlite(#[source] rusqlite::Error),
    #[error("the database could not be migrated: {}", migration_reason(.0))]
    Migration(#[source] MigrationError),
}

impl From<rusqlite::Error> for OpenError {
    fn from(error: rusqlite::Error) -> Self {
        match code_of(&error) {
            Some(code) if is_damage(code) => Self::Damaged(*code),
            _ => Self::Sqlite(error),
        }
    }
}

impl From<MigrationError> for OpenError {
    fn from(error: MigrationError) -> Self {
        match &error {
            MigrationError::RusqliteError { err, .. } => match code_of(err) {
                Some(code) if is_damage(code) => Self::Damaged(*code),
                _ => Self::Migration(error),
            },
            _ => Self::Migration(error),
        }
    }
}

fn is_damage(error: &ffi::Error) -> bool {
    matches!(error.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
}

fn code_of(error: &rusqlite::Error) -> Option<&ffi::Error> {
    match error {
        rusqlite::Error::SqliteFailure(error, _) | rusqlite::Error::SqlInputError { error, .. } => Some(error),
        _ => None,
    }
}

/// Leaves out the message of the original error, which can quote SQL or a path.
fn reason(error: &rusqlite::Error) -> String {
    match code_of(error) {
        Some(code) => code.to_string(),
        None => "it holds something unexpected".to_owned(),
    }
}

/// Leaves out the same.
fn migration_reason(error: &MigrationError) -> String {
    match error {
        MigrationError::RusqliteError { err, .. } => reason(err),
        MigrationError::ForeignKeyCheck(_) => "a row refers to another that doesn't exist".to_owned(),
        _ => "it holds something unexpected".to_owned(),
    }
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
    #[error("the database could not be read or written: {0}")]
    Sqlite(#[source] ffi::Error),
}

impl WriteError {
    /// Whether the database is damaged, so that nothing more may be written to it.
    pub fn is_corruption(&self) -> bool {
        matches!(self, Self::Sqlite(error) if is_damage(error))
    }

    pub fn reason(&self) -> StoringFailureReason {
        let Self::Sqlite(error) = self else {
            return StoringFailureReason::Other;
        };
        match error.code {
            ErrorCode::DiskFull => StoringFailureReason::DiskFull,
            ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => StoringFailureReason::DatabaseLocked,
            ErrorCode::ReadOnly | ErrorCode::PermissionDenied => StoringFailureReason::DatabaseReadOnly,
            ErrorCode::SystemIoFailure => StoringFailureReason::DiskError,
            _ => StoringFailureReason::Other,
        }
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
    #[error("a total is too large")]
    TotalTooLarge,
    #[error("the database could not be read")]
    Sqlite(#[source] ffi::Error),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn while_migrating(code: i32) -> OpenError {
        let err = rusqlite::Error::SqliteFailure(ffi::Error::new(code), Some("secret".to_owned()));
        let query = "SELECT 'secret'".to_owned();
        MigrationError::RusqliteError { query, err }.into()
    }

    #[test]
    fn damage_found_while_migrating_is_reported_as_such() {
        for code in [ffi::SQLITE_CORRUPT, ffi::SQLITE_CORRUPT_INDEX, ffi::SQLITE_NOTADB] {
            assert!(matches!(while_migrating(code), OpenError::Damaged(_)), "{code}");
        }
    }

    #[test]
    fn why_a_migration_failed_is_said_without_quoting_it() {
        let error = while_migrating(ffi::SQLITE_FULL).to_string();
        assert!(
            error.starts_with("the database could not be migrated: Error code 13: "),
            "{error}"
        );
        assert!(!error.contains("secret"), "{error}");
    }
}
