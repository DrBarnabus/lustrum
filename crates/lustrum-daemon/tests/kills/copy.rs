use std::{
    fs::{self, File, TryLockError},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use duckdb::{Config, Connection};
use lustrum_daemon::DataFolder;

use crate::lustrumd::{PATIENCE, wait_closely};

/// DuckDB starts a checkpoint once its log is larger than this.
const CHECKPOINT_BYTES: u64 = 16 * 1024 * 1024;
/// The start of the log entry that DuckDB writes when it begins a checkpoint. The log is removed when it is complete.
const CHECKPOINT_ENTRY: &[u8] = &[100, 0, 99];
const END_BYTES: u64 = 128;
/// DuckDB writes three headers, one after another, when it creates a database.
const HEADER_BYTES: u64 = 3 * 4096;
const LARGEST_TABLES: &[&str] = &["message", "model_call", "tool_call"];

fn log(copy: &Path) -> PathBuf {
    copy.with_added_extension("wal")
}

pub fn log_length(folder: &DataFolder) -> Option<u64> {
    Some(fs::metadata(log(&folder.copy())).ok()?.len())
}

/// Identifies the checkpoint that has begun but not ended, if there is one. Without a worker, it was cut short.
pub fn unfinished_checkpoint(folder: &DataFolder) -> Option<(u64, Vec<u8>)> {
    let mut log = File::open(log(&folder.copy())).ok()?;
    let length = log.metadata().unwrap().len();
    log.seek(SeekFrom::Start(length.saturating_sub(END_BYTES))).unwrap();
    let mut end = Vec::new();
    log.read_to_end(&mut end).unwrap();
    end.windows(CHECKPOINT_ENTRY.len())
        .any(|bytes| bytes == CHECKPOINT_ENTRY)
        .then_some((length, end))
}

/// Also true once the checkpoint has ended.
pub fn has_begun_checkpoint(folder: &DataFolder, old_log_length: Option<u64>) -> bool {
    // The commit that sets off the checkpoint makes the log grow first, and takes milliseconds to reach the disk.
    let length = log_length(folder);
    length < old_log_length || (length > old_log_length && unfinished_checkpoint(folder).is_some())
}

fn lock_file(folder: &DataFolder) -> PathBuf {
    folder.copy().with_added_extension("lock")
}

/// Keeps every worker away from the copy until it is dropped.
pub fn lock(folder: &DataFolder) -> File {
    let lock = File::create(lock_file(folder)).unwrap();
    wait_closely("every worker lets go of the copy", || lock.try_lock().is_ok());
    lock
}

pub fn is_in_use(folder: &DataFolder) -> bool {
    let Ok(lock) = File::open(lock_file(folder)) else {
        return false;
    };
    matches!(lock.try_lock(), Err(TryLockError::WouldBlock))
}

/// DuckDB can't tell such a file from a damaged one.
pub fn lacks_headers(folder: &DataFolder) -> bool {
    fs::metadata(folder.copy()).is_ok_and(|copy| copy.len() < HEADER_BYTES)
}

pub fn has_headers(folder: &DataFolder) -> bool {
    fs::metadata(folder.copy()).is_ok_and(|copy| copy.len() >= HEADER_BYTES)
}

pub fn remove(folder: &DataFolder) {
    if folder.copy().exists() {
        fs::remove_file(folder.copy()).unwrap();
    }
}

pub fn open(copy: &Path) -> Connection {
    let try_open = || {
        let config = Config::default()
            .enable_autoload_extension(false)?
            .enable_external_access(false)?;
        Connection::open_with_flags(copy, config)
    };
    retry_while(|error| error.to_string().starts_with("IO Error"), try_open).unwrap()
}

/// On Windows, a virus scanner may have a new file open for a moment.
pub fn retry_while<T, E>(is_in_use: impl Fn(&E) -> bool, mut try_open: impl FnMut() -> Result<T, E>) -> Result<T, E> {
    let started = Instant::now();
    loop {
        match try_open() {
            Err(error) if is_in_use(&error) && started.elapsed() < PATIENCE => thread::sleep(Duration::from_millis(5)),
            result => return result,
        }
    }
}

/// Makes the next commit start a checkpoint that lasts far longer than it takes to kill a worker.
pub fn fill_log(folder: &DataFolder) {
    let copy = open(&folder.copy());
    // Fewer rows than a row group, because DuckDB writes whole ones straight to the database instead of the log.
    copy.execute_batch(&format!(
        "SET checkpoint_threshold = '1GB';
         PRAGMA disable_checkpoint_on_shutdown;
         CREATE OR REPLACE TABLE padding (value VARCHAR);
         INSERT INTO padding SELECT repeat(md5(row::VARCHAR), 8) FROM range({CHECKPOINT_BYTES} // 256) AS rows (row);"
    ))
    .unwrap();
    for table in LARGEST_TABLES {
        copy.execute_batch(&format!(
            "CREATE TEMP TABLE same AS SELECT * FROM {table};
             BEGIN;
             DELETE FROM {table};
             INSERT INTO {table} SELECT * FROM same;
             COMMIT;
             DROP TABLE same;"
        ))
        .unwrap();
    }
    drop(copy);
    assert!(log_length(folder) > Some(CHECKPOINT_BYTES));
}
