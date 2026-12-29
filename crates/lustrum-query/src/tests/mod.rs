mod activity;
mod agreement;
mod changes;
mod client_requests;
mod comparison;
mod efficiency;
mod facts;
mod filtered;
mod findings;
mod one_session;
mod overview;
mod rebuild;
mod report;
mod same_facts;
mod sessions;
mod slices;
mod sums;
mod tools;
mod work;

use std::path::PathBuf;

use duckdb::Connection;
use lustrum_model::{Batch, Source, SourceMode, SourceState};
use lustrum_store::{ReadOnlyStore, Store};
use tempfile::TempDir;

use crate::{Opened, RebuildReason, Replica, ReplicaError, replica::config};
use comparison::{FACTS, assert_same_facts, rows_in_copy, rows_in_sqlite};
use facts::{AGENT, SOURCES};

fn names_in_copy(copy: &Connection, query: &str) -> Vec<String> {
    let mut statement = copy.prepare(query).unwrap();
    let names = statement.query_map([], |row| row.get(0)).unwrap();
    names.collect::<Result<_, _>>().unwrap()
}

/// A store and the place for its copy, both in a temporary folder.
struct Fixture {
    store: Store,
    folder: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path().join("store.db")).unwrap();
        let mut fixture = Self { store, folder };
        fixture.register_sources();
        fixture
    }

    fn with(batch: &Batch) -> Self {
        let mut fixture = Self::new();
        fixture.store.apply(batch).unwrap();
        fixture
    }

    fn register_sources(&mut self) {
        for name in SOURCES {
            self.store
                .register_source(&Source {
                    name: name.to_owned(),
                    path: format!("/home/sam/{name}"),
                    agent_type: AGENT.to_owned(),
                    mode: SourceMode::Auto,
                    state: SourceState::Online,
                })
                .unwrap();
        }
    }

    fn database(&self) -> PathBuf {
        self.folder.path().join("store.db")
    }

    fn copy(&self) -> PathBuf {
        self.folder.path().join("analytics.duckdb")
    }

    fn reader(&self) -> ReadOnlyStore {
        ReadOnlyStore::open(self.database()).unwrap()
    }

    fn try_open(&self) -> Result<Opened, ReplicaError> {
        Replica::open(self.copy(), &mut self.reader())
    }

    #[track_caller]
    fn open(&self) -> Replica {
        let opened = self.try_open().unwrap();
        assert!(opened.rebuilt.is_none(), "{:?}", opened.rebuilt);
        opened.replica
    }

    #[track_caller]
    fn rebuild(&self) -> (Replica, RebuildReason) {
        let opened = self.try_open().unwrap();
        (opened.replica, opened.rebuilt.expect("the copy should not be kept"))
    }

    /// Changes the copy behind Lustrum's back.
    fn tamper(&self, statements: &str) {
        let copy = Connection::open_with_flags(self.copy(), config().unwrap()).unwrap();
        copy.execute_batch(statements).unwrap();
    }

    #[track_caller]
    fn assert_same_facts(&self, replica: &Replica) {
        let database = rusqlite::Connection::open(self.database()).unwrap();
        assert_same_facts(&database, &replica.connection);
    }
}

#[test]
fn every_table_and_column_of_the_copy_is_compared() {
    let fixture = Fixture::new();
    let (replica, _) = fixture.rebuild();
    let database = rusqlite::Connection::open(fixture.database()).unwrap();

    let tables = names_in_copy(
        &replica.connection,
        "SELECT table_name FROM duckdb_tables() WHERE table_name <> 'copy_state' ORDER BY table_name",
    );
    let mut compared: Vec<_> = FACTS.iter().map(|(table, _)| *table).collect();
    compared.sort();
    assert_eq!(tables, compared);

    for (table, query) in FACTS {
        let (mut compared, _) = rows_in_sqlite(&database, query);
        compared.sort();
        let columns = names_in_copy(
            &replica.connection,
            &format!("SELECT column_name FROM duckdb_columns() WHERE table_name = '{table}' ORDER BY column_name"),
        );
        assert_eq!(columns, compared, "{table}");
    }
}

#[test]
fn duckdb_uses_at_most_four_threads() {
    let fixture = Fixture::new();
    let (replica, _) = fixture.rebuild();
    let query = "SELECT current_setting('threads')::BIGINT";
    let threads: i64 = replica.connection.query_row(query, [], |row| row.get(0)).unwrap();
    let available = std::thread::available_parallelism().unwrap().get();
    assert_eq!(threads, available.min(4) as i64);
}

#[test]
fn extensions_are_never_downloaded_or_loaded() {
    let fixture = Fixture::new();
    let (replica, _) = fixture.rebuild();
    drop(replica);
    let replica = fixture.open();
    let copy = &replica.connection;

    for setting in ["autoinstall_known_extensions", "autoload_known_extensions"] {
        let value: bool = copy
            .query_row("SELECT current_setting(?)", [setting], |row| row.get(0))
            .unwrap();
        assert!(!value, "{setting}");
    }

    let extensions = fixture.folder.path().join("extensions");
    copy.execute_batch(&format!(
        "SET extension_directory = '{}'; SET custom_extension_repository = 'http://127.0.0.1:9';",
        extensions.display()
    ))
    .unwrap();

    let error = copy
        .execute_batch("SELECT * FROM sqlite_scan('store.db', 'message')")
        .unwrap_err();
    assert!(error.to_string().contains("sqlite_scan"), "{error}");
    for statement in ["INSTALL sqlite", "LOAD sqlite"] {
        let error = copy.execute_batch(statement).unwrap_err().to_string();
        assert!(error.contains("disabled"), "{statement}: {error}");
    }
    assert!(!extensions.exists());
}
