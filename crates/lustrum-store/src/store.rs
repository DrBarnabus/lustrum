use std::path::Path;

use rusqlite::{Connection, OpenFlags, config::DbConfig};

use crate::{OpenError, schema, write::Caches};

const PREPARED_STATEMENTS: usize = 128;
const WAL_SIZE_LIMIT_BYTES: i64 = 64 * 1024 * 1024;

#[derive(Debug)]
pub struct Store {
    pub(crate) connection: Connection,
    pub(crate) caches: Caches,
    pub(crate) has_write_run: bool,
}

impl Store {
    /// The caller must make sure that no other process has the database open for writing.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OpenError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection = Connection::open_with_flags(path, flags)?;

        // Closing the last connection normally copies the log into the database, which would change
        // a database that is refused here.
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        schema::refuse_foreign(&connection)?;
        schema::refuse_newer(&connection)?;
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;

        configure_for_writing(&connection)?;
        schema::migrate(&mut connection)?;
        keep_cached_statements(&connection)?;
        connection.set_prepared_statement_cache_capacity(PREPARED_STATEMENTS);
        Ok(Self {
            connection,
            caches: Caches::default(),
            has_write_run: false,
        })
    }

    pub fn schema_version(&self) -> Result<u32, OpenError> {
        Ok(schema::version(&self.connection)?)
    }
}

#[derive(Debug)]
pub struct ReadOnlyStore {
    pub(crate) connection: Connection,
}

impl ReadOnlyStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OpenError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(path, flags)?;
        connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
        schema::refuse_foreign(&connection)?;
        schema::refuse_newer(&connection)?;
        schema::refuse_older(&connection)?;
        keep_cached_statements(&connection)?;
        connection.set_prepared_statement_cache_capacity(PREPARED_STATEMENTS);
        Ok(Self { connection })
    }

    pub fn schema_version(&self) -> Result<u32, OpenError> {
        Ok(schema::version(&self.connection)?)
    }
}

/// By default, SQLite prepares many cached statements again each time they are used, to plan for their values. No plan here
/// depends on them.
fn keep_cached_statements(connection: &Connection) -> Result<(), OpenError> {
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
    Ok(())
}

fn configure_for_writing(connection: &Connection) -> Result<(), OpenError> {
    let journal_mode: String = connection.pragma_update_and_check(None, "journal_mode", "wal", |row| row.get(0))?;
    if journal_mode != "wal" {
        return Err(OpenError::WriteAheadLogUnavailable);
    }
    connection.pragma_update(None, "synchronous", "full")?;
    connection.pragma_update(None, "fullfsync", true)?;
    connection.pragma_update(None, "checkpoint_fullfsync", true)?;
    connection.pragma_update(None, "journal_size_limit", WAL_SIZE_LIMIT_BYTES)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, fs, path::PathBuf};

    use rusqlite::{ErrorCode, StatementStatus, types::FromSql};
    use tempfile::TempDir;

    use super::*;

    const INSERT_MODEL: &str = "INSERT INTO model (change_number, name) VALUES (1, 'model-a')";

    fn folder_and_database() -> (TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("store.db");
        (folder, path)
    }

    fn files(folder: &TempDir) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(folder.path())
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                (name, fs::read(entry.path()).unwrap())
            })
            .collect()
    }

    fn pragma<T: FromSql>(connection: &Connection, name: &str) -> T {
        connection.pragma_query_value(None, name, |row| row.get(0)).unwrap()
    }

    fn model_count(connection: &Connection) -> i64 {
        connection
            .query_row("SELECT count(*) FROM model", [], |row| row.get(0))
            .unwrap()
    }

    /// How often a cached statement is prepared again when it is used a few times.
    fn times_prepared_again(connection: &Connection) -> i32 {
        let query = "SELECT position FROM message JOIN model_call ON message_id = message.id WHERE message.id = ?1";
        let cached = || connection.prepare_cached(query).unwrap();
        for id in 1..5 {
            assert!(!cached().exists([id]).unwrap());
        }
        cached().get_status(StatementStatus::RePrepare)
    }

    fn write_newer_database_with_unmerged_log(path: &Path) {
        drop(Store::open(path).unwrap());
        let connection = Connection::open(path).unwrap();
        connection
            .set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .unwrap();
        connection.pragma_update(None, "user_version", 99).unwrap();
        connection.execute(INSERT_MODEL, []).unwrap();
    }

    #[test]
    fn a_new_database_is_migrated_and_configured() {
        let (_folder, path) = folder_and_database();

        let store = Store::open(&path).unwrap();

        assert_eq!(store.schema_version().unwrap(), 1);
        assert_eq!(pragma::<String>(&store.connection, "journal_mode"), "wal");
        assert_eq!(pragma::<i64>(&store.connection, "synchronous"), 2);
        assert_eq!(pragma::<i64>(&store.connection, "fullfsync"), 1);
        assert_eq!(pragma::<i64>(&store.connection, "checkpoint_fullfsync"), 1);
        assert_eq!(pragma::<i64>(&store.connection, "application_id"), 0x4C73_7472);
        assert_eq!(pragma::<i64>(&store.connection, "foreign_keys"), 1);
        assert_eq!(
            pragma::<i64>(&store.connection, "journal_size_limit"),
            WAL_SIZE_LIMIT_BYTES
        );
    }

    #[test]
    fn no_cached_statement_is_prepared_again() {
        let (_folder, path) = folder_and_database();
        let connection = Store::open(&path).unwrap().connection;
        assert_eq!(times_prepared_again(&connection), 0);
        assert_eq!(times_prepared_again(&ReadOnlyStore::open(&path).unwrap().connection), 0);

        // The statement is one that SQLite would prepare again.
        let connection = Store::open(&path).unwrap().connection;
        connection
            .set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, false)
            .unwrap();
        assert_ne!(times_prepared_again(&connection), 0);
    }

    #[test]
    fn opening_again_changes_nothing() {
        let (folder, path) = folder_and_database();
        let store = Store::open(&path).unwrap();
        store.connection.execute(INSERT_MODEL, []).unwrap();
        drop(store);
        let before = files(&folder);

        let store = Store::open(&path).unwrap();

        assert_eq!(model_count(&store.connection), 1);
        drop(store);
        assert_eq!(files(&folder), before);
    }

    #[test]
    fn a_newer_database_is_refused_and_left_untouched() {
        let (folder, path) = folder_and_database();
        write_newer_database_with_unmerged_log(&path);
        let mut before = files(&folder);
        assert!(!before["store.db-wal"].is_empty());

        for result in [Store::open(&path).map(drop), ReadOnlyStore::open(&path).map(drop)] {
            assert!(matches!(
                result,
                Err(OpenError::NewerSchema {
                    found: 99,
                    supported: 1
                })
            ));
        }

        let mut after = files(&folder);
        before.remove("store.db-shm");
        after.remove("store.db-shm");
        assert_eq!(after, before);
    }

    #[test]
    fn another_programs_database_is_refused_and_left_untouched() {
        for contents in [
            "CREATE TABLE note (body TEXT);",
            "PRAGMA application_id = 7;",
            "PRAGMA user_version = 1;",
            "CREATE TABLE note (body TEXT); PRAGMA user_version = 99;",
        ] {
            let (folder, path) = folder_and_database();
            Connection::open(&path).unwrap().execute_batch(contents).unwrap();
            let before = files(&folder);

            for result in [Store::open(&path).map(drop), ReadOnlyStore::open(&path).map(drop)] {
                assert!(matches!(result, Err(OpenError::NotLustrum)), "{contents}");
            }

            assert_eq!(files(&folder), before, "{contents}");
        }
    }

    #[test]
    fn a_file_that_is_not_a_database_is_refused_and_left_untouched() {
        let (folder, path) = folder_and_database();
        fs::write(&path, "not a database ".repeat(500)).unwrap();
        let before = files(&folder);

        let error = Store::open(&path).unwrap_err();

        assert!(matches!(error, OpenError::Damaged(error) if error.code == ErrorCode::NotADatabase));
        assert_eq!(files(&folder), before);
    }

    #[test]
    fn a_damaged_database_is_reported_as_such_and_left_untouched() {
        let (folder, path) = folder_and_database();
        drop(Store::open(&path).unwrap());
        let whole = fs::read(&path).unwrap();
        let mut damaged = Vec::new();
        for length in [50, 512, 4096, whole.len() / 2, whole.len() - 4096] {
            damaged.push((format!("cut to {length} bytes"), whole[..length].to_vec()));
        }
        for (part, range) in [("header", 0..16), ("schema", 100..4096)] {
            let mut bytes = whole.clone();
            bytes[range].fill(0xFF);
            damaged.push((format!("without its {part}"), bytes));
        }

        for (what, bytes) in damaged {
            fs::write(&path, bytes).unwrap();
            let before = files(&folder);
            let results = [Store::open(&path).map(drop), ReadOnlyStore::open(&path).map(drop)];
            for result in results {
                let error = result.expect_err(&what);
                assert!(matches!(error, OpenError::Damaged(_)), "{what}: {error:?}");
                assert!(
                    error
                        .to_string()
                        .starts_with("the database is damaged. The file is kept")
                );
            }
            assert_eq!(files(&folder)["store.db"], before["store.db"], "{what}");
        }
    }

    #[test]
    fn why_a_database_cannot_be_opened_is_said_without_its_path() {
        let (folder, _) = folder_and_database();

        let error = Store::open(folder.path()).unwrap_err().to_string();

        assert!(
            error.starts_with("the database could not be opened: Error code "),
            "{error}"
        );
        let name = folder.path().file_name().unwrap().to_str().unwrap();
        assert!(!error.contains(name), "{error}");
    }

    #[test]
    fn a_read_only_store_sees_commits_made_after_it_opened() {
        let (_folder, path) = folder_and_database();
        let store = Store::open(&path).unwrap();
        let reader = ReadOnlyStore::open(&path).unwrap();
        assert_eq!(model_count(&reader.connection), 0);

        store.connection.execute(INSERT_MODEL, []).unwrap();

        assert_eq!(reader.schema_version().unwrap(), 1);
        assert_eq!(model_count(&reader.connection), 1);
    }

    #[test]
    fn a_read_only_store_sees_only_commits_after_the_writer_dies_mid_transaction() {
        let (folder, path) = folder_and_database();
        let store = Store::open(&path).unwrap();
        store.connection.execute(INSERT_MODEL, []).unwrap();
        let committed_log_size = files(&folder)["store.db-wal"].len();
        store
            .connection
            .execute_batch(
                "PRAGMA cache_size = 1;
                 BEGIN;
                 WITH RECURSIVE numbers (n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < 5000)
                     INSERT INTO model (change_number, name) SELECT 2, 'unfinished-' || n FROM numbers;",
            )
            .unwrap();

        let (_after_death, copy) = folder_and_database();
        fs::copy(&path, &copy).unwrap();
        fs::copy(path.with_extension("db-wal"), copy.with_extension("db-wal")).unwrap();
        let copied_log_size = fs::metadata(copy.with_extension("db-wal")).unwrap().len();
        assert!(copied_log_size > committed_log_size as u64);

        assert_eq!(model_count(&ReadOnlyStore::open(&copy).unwrap().connection), 1);
    }

    #[test]
    fn a_read_only_store_cannot_write() {
        let (_folder, path) = folder_and_database();
        drop(Store::open(&path).unwrap());
        let reader = ReadOnlyStore::open(&path).unwrap();

        let error = reader.connection.execute(INSERT_MODEL, []).unwrap_err();

        assert_eq!(error.sqlite_error_code(), Some(ErrorCode::ReadOnly));
    }

    #[test]
    fn a_read_only_store_does_not_create_a_database() {
        let (folder, path) = folder_and_database();

        let error = ReadOnlyStore::open(&path).unwrap_err();

        assert!(matches!(error, OpenError::Sqlite(error)
            if error.sqlite_error_code() == Some(ErrorCode::CannotOpen)));
        assert_eq!(files(&folder), BTreeMap::new());
    }

    #[test]
    fn a_read_only_store_does_not_migrate() {
        let (folder, path) = folder_and_database();
        fs::write(&path, []).unwrap();
        let before = files(&folder);

        let error = ReadOnlyStore::open(&path).unwrap_err();

        assert!(matches!(error, OpenError::OlderSchema { found: 0, supported: 1 }));
        assert_eq!(files(&folder), before);
    }
}
