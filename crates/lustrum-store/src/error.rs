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
