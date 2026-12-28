use std::{
    error::Error,
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read},
    path::{Path, PathBuf},
    thread,
};

use duckdb::{Config, Connection, Transaction, params};
use lustrum_model::Timestamp;
use lustrum_store::{Position, ReadOnlyStore, Snapshot};

use crate::{DuckDbError, ReplicaError, table::TABLES};

const SCHEMA: &str = include_str!("schema.sql");
/// A copy made by another version is rebuilt, because what that version put in a column may differ.
const LAYOUT: &str = concat!("-- ", env!("CARGO_PKG_VERSION"), "\n", include_str!("schema.sql"));
/// With more, DuckDB's threads mostly wait for each other on queries as small as ours.
const MOST_THREADS: usize = 4;
/// How long the copy's log may become before DuckDB merges it into the copy. Every open replays the log first, at about
/// 0.2 s for each MiB.
const LONGEST_LOG: &str = "256KiB";
/// Of an insert with at least this many rows, DuckDB only logs where in the copy's file it is.
pub const ROW_GROUP: usize = 122_880;
const SQLITE_HEADER: &[u8] = b"SQLite format 3\0";
/// The standard library has no [`io::ErrorKind`] for it.
const WINDOWS_SHARING_VIOLATION: i32 = 32;

/// A disposable copy of the main database, arranged for analytics.
///
/// After any error, drop it and open it again. If DuckDB failed in a way that casts doubt on the copy's file, a mark is
/// left beside it and that open rebuilds it, unless the mark couldn't be written. Damage is only noticed once the
/// damaged part is read.
#[derive(Debug)]
pub struct Replica {
    pub(crate) connection: Connection,
    position: Position,
    changed_at: Option<Timestamp>,
    mark: PathBuf,
    // Released last, once the connection has closed its files.
    _lock: File,
}

#[derive(Debug)]
pub struct Opened {
    pub replica: Replica,
    /// `None` if the existing copy was kept.
    pub rebuilt: Option<RebuildReason>,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum RebuildReason {
    Missing,
    /// DuckDB couldn't open, read or update it.
    Damaged(DuckDbError),
    /// While it was last open, DuckDB failed in a way that casts doubt on its file.
    MarkedAsDamaged,
    Unfinished,
    /// Made by a version of Lustrum that arranges the copy differently.
    OtherLayout,
    OtherSchemaVersion,
    /// Made from another database, or from this one before it was restored from a backup.
    OtherHistory,
    /// It doesn't have as many rows in this table as the main database.
    Drifted(&'static str),
}

impl Replica {
    /// Opens the copy and brings it up to date, or builds it again if it is missing or can't be trusted.
    pub fn open(path: impl AsRef<Path>, store: &mut ReadOnlyStore) -> Result<Opened, ReplicaError> {
        let path = path.as_ref();
        let lock = lock(path)?;
        refuse_sqlite_database(path)?;
        for file in [
            path.to_owned(),
            path.with_added_extension("wal"),
            path.with_added_extension("wal.checkpoint"),
        ] {
            open_unless_in_use(&file, &exclusively())?;
        }
        let snapshot = store.snapshot()?;
        let mark = path.with_added_extension("damaged");
        let existing = if mark.try_exists()? {
            Ok(Err(RebuildReason::MarkedAsDamaged))
        } else {
            open_existing(path, &snapshot)
        };
        let (kept, rebuilt) = match existing {
            Ok(Ok(connection)) => (connection, None),
            Ok(Err(reason)) => (build(path, &snapshot)?, Some(reason)),
            Err(ReplicaError::DuckDb(error)) => (build(path, &snapshot)?, Some(RebuildReason::Damaged(error))),
            Err(error) => return Err(error),
        };
        if rebuilt.is_some()
            && let Err(error) = unless_missing(fs::remove_file(&mark))
        {
            tracing::warn!("the next open will rebuild the analytics copy again: {error}");
        }
        Ok(Opened {
            replica: Self {
                connection: kept,
                position: snapshot.position(),
                changed_at: snapshot.changed_at(),
                mark,
                _lock: lock,
            },
            rebuilt,
        })
    }

    /// Applies everything committed since the last time, or nothing at all. Returns the main database as the copy now has
    /// it.
    pub fn catch_up<'a>(&mut self, store: &'a mut ReadOnlyStore) -> Result<Snapshot<'a>, ReplicaError> {
        let snapshot = store.snapshot()?;
        if snapshot.position() == self.position {
            return Ok(snapshot);
        }
        if !snapshot.includes(self.position)? {
            return Err(ReplicaError::OtherHistory);
        }
        self.using_copy(|copy| apply_changes(copy, &snapshot, self.position))?;
        self.position = snapshot.position();
        self.changed_at = snapshot.changed_at();
        Ok(snapshot)
    }

    pub fn position(&self) -> Position {
        self.position
    }

    /// When the latest change that the copy has was stored, or `None` if nothing ever was.
    pub fn changed_at(&self) -> Option<Timestamp> {
        self.changed_at
    }

    /// Has DuckDB print a JSON profile of every later statement on standard error.
    pub fn print_profiles(&self) -> Result<(), ReplicaError> {
        self.using_copy(|copy| Ok(copy.execute_batch("PRAGMA enable_profiling = 'json'")?))
    }

    /// Everything done with an open copy goes through this, so that doubt about its file is not forgotten.
    pub(crate) fn using_copy<T, E: Error + 'static>(
        &self,
        work: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        work(&self.connection).inspect_err(|error| {
            let cause = error.source().and_then(|cause| cause.downcast_ref::<DuckDbError>());
            if cause.is_some_and(DuckDbError::casts_doubt_on_the_file) {
                let _ = File::create(&self.mark);
            }
        })
    }
}

fn lock(path: &Path) -> Result<File, ReplicaError> {
    let lock = File::create(path.with_added_extension("lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(TryLockError::WouldBlock) => Err(ReplicaError::InUse),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn refuse_sqlite_database(path: &Path) -> Result<(), ReplicaError> {
    // Shared, because SQLite may have it open.
    let Some(file) = open_unless_in_use(path, OpenOptions::new().read(true))? else {
        return Ok(());
    };
    let mut start = Vec::new();
    file.take(SQLITE_HEADER.len() as u64).read_to_end(&mut start)?;
    if start == SQLITE_HEADER {
        return Err(ReplicaError::SqliteDatabase);
    }
    Ok(())
}

/// `None` if there is no such file.
///
/// On Windows, nobody else can read a file that DuckDB has open, and a process that is ending may let go of the lock
/// before DuckDB's files.
fn open_unless_in_use(path: &Path, options: &OpenOptions) -> Result<Option<File>, ReplicaError> {
    match options.open(path) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) if cfg!(windows) && error.raw_os_error() == Some(WINDOWS_SHARING_VIOLATION) => {
            Err(ReplicaError::InUse)
        }
        Err(error) => Err(error.into()),
    }
}

/// On Windows, DuckDB can't open or replace a file that anyone else has open, even if they only read it.
fn exclusively() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    options
}

/// The only way a DuckDB database may be opened. By default, a query that needs an extension would download it.
pub fn config() -> duckdb::Result<Config> {
    let threads = thread::available_parallelism().map_or(MOST_THREADS, |threads| threads.get().min(MOST_THREADS));
    Config::default()
        .enable_autoload_extension(false)?
        .enable_external_access(false)?
        .with("threads", threads.to_string())?
        .with("checkpoint_threshold", LONGEST_LOG)
}

fn open_existing(path: &Path, snapshot: &Snapshot<'_>) -> Result<Result<Connection, RebuildReason>, ReplicaError> {
    if !path.try_exists()? {
        return Ok(Err(RebuildReason::Missing));
    }
    let connection = Connection::open_with_flags(path, config()?)?;
    let has_state: bool = connection.query_row(
        "SELECT count(*) > 0 FROM duckdb_tables() WHERE table_name = 'copy_state'",
        [],
        |row| row.get(0),
    )?;
    if !has_state {
        return Ok(Err(RebuildReason::Unfinished));
    }
    let layout: String = connection.query_row("SELECT layout FROM copy_state", [], |row| row.get(0))?;
    if layout != LAYOUT {
        return Ok(Err(RebuildReason::OtherLayout));
    }
    let (schema_version, position): (u32, _) = connection.query_row(
        "SELECT schema_version, write_run, change_number FROM copy_state",
        [],
        |row| {
            let position = Position {
                write_run: row.get(1)?,
                change_number: row.get(2)?,
            };
            Ok((row.get(0)?, position))
        },
    )?;
    if schema_version != snapshot.schema_version() {
        return Ok(Err(RebuildReason::OtherSchemaVersion));
    }
    if !snapshot.includes(position)? {
        return Ok(Err(RebuildReason::OtherHistory));
    }
    if position != snapshot.position() {
        apply_changes(&connection, snapshot, position)?;
    }
    Ok(match drifted_table(&connection, snapshot)? {
        Some(table) => Err(RebuildReason::Drifted(table)),
        None => Ok(connection),
    })
}

fn drifted_table(connection: &Connection, snapshot: &Snapshot<'_>) -> Result<Option<&'static str>, ReplicaError> {
    for table in TABLES {
        if !(table.has_same_count)(connection, snapshot)? {
            return Ok(Some(table.name));
        }
    }
    Ok(None)
}

fn apply_changes(connection: &Connection, snapshot: &Snapshot<'_>, from: Position) -> Result<(), ReplicaError> {
    let transaction = connection.unchecked_transaction()?;
    let mut most_inserted = 0;
    for table in TABLES {
        let inserted = (table.replace)(&transaction, snapshot, from.change_number)?;
        most_inserted = most_inserted.max(inserted);
    }
    let to = snapshot.position();
    transaction.execute(
        "UPDATE copy_state SET write_run = ?, change_number = ?",
        params![to.write_run, to.change_number],
    )?;
    transaction.commit()?;
    if most_inserted >= ROW_GROUP {
        checkpoint(connection)?;
    }
    Ok(())
}

/// DuckDB loses the statistics that it plans queries with if it has to replay a large insert from the log.
fn checkpoint(connection: &Connection) -> duckdb::Result<()> {
    connection.execute_batch("CHECKPOINT")
}

/// Commits once, at the end, so a build that was cut short leaves a file without any tables.
pub fn build(path: &Path, snapshot: &Snapshot<'_>) -> Result<Connection, ReplicaError> {
    remove_files(path)?;
    // What was written so far could keep a full disk full.
    create(path, snapshot).inspect_err(|_| {
        let _ = remove_files(path);
    })
}

/// Closes the file again if it fails.
fn create(path: &Path, snapshot: &Snapshot<'_>) -> Result<Connection, ReplicaError> {
    let mut connection = Connection::open_with_flags(path, config()?)?;
    let transaction = connection.transaction()?;
    fill(&transaction, snapshot)?;
    transaction.commit()?;
    checkpoint(&connection)?;
    Ok(connection)
}

pub fn fill(transaction: &Transaction<'_>, snapshot: &Snapshot<'_>) -> Result<(), ReplicaError> {
    transaction.execute_batch(SCHEMA)?;
    for table in TABLES {
        (table.fill)(transaction, snapshot)?;
    }
    let position = snapshot.position();
    transaction.execute(
        "INSERT INTO copy_state VALUES (?, ?, ?, ?)",
        params![
            snapshot.schema_version(),
            LAYOUT,
            position.write_run,
            position.change_number
        ],
    )?;
    Ok(())
}

/// The database goes first. If this is cut short, what remains is still seen as a missing copy.
fn remove_files(path: &Path) -> io::Result<()> {
    let beside = |extension| -> PathBuf { path.with_added_extension(extension) };
    for file in [
        path.to_owned(),
        beside("wal"),
        beside("wal.checkpoint"),
        beside("wal.recovery"),
    ] {
        unless_missing(fs::remove_file(file))?;
    }
    unless_missing(fs::remove_dir_all(beside("tmp")))
}

fn unless_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
