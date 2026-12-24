mod changes;
mod facts;
mod rebuild;
mod same_facts;

use std::path::PathBuf;

use duckdb::Connection;
use lustrum_model::{Batch, Source, SourceMode, SourceState};
use lustrum_store::{ReadOnlyStore, Store};
use tempfile::TempDir;

use crate::{Opened, RebuildReason, Replica, ReplicaError, replica::config};
use facts::{AGENT, SOURCES};

/// Each table of the copy, read straight from SQLite's own tables. The names are those of the copy's columns.
const FACTS: &[(&str, &str)] = &[
    ("source", "SELECT id, name FROM source"),
    ("project", "SELECT id, root_path, host, display_name FROM project"),
    ("model", "SELECT id, name FROM model"),
    ("tool", "SELECT id, name, kind, mcp_server FROM tool"),
    ("descriptor", "SELECT id, value FROM descriptor"),
    ("location", "SELECT id, host, branch, worktree FROM location"),
    (
        "session",
        "SELECT id, agent_type, external_id, project_id, title, first_event_at, last_event_at FROM session",
    ),
    (
        "thread",
        "SELECT id, session_id, length(external_id) = 0 AS is_main, subagent_type, parent_thread_id FROM thread",
    ),
    (
        "turn",
        "SELECT id, thread_id, started_at,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id
         FROM turn",
    ),
    (
        "turn_span",
        "SELECT turn_id, turn_span.external_id, ended_at, duration_ms, thread_id,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id
         FROM turn_span, turn WHERE turn.id = turn_id",
    ),
    (
        "message",
        "SELECT id, thread_id, turn_id, location_id, occurred_at, ended_at,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id,
                (SELECT source_id FROM source_item WHERE source_item.id = source_item_id) AS source_id
         FROM message",
    ),
    (
        "model_call",
        "SELECT message_id, position, model_id, input_tokens, output_tokens, thinking_tokens, cache_read_tokens,
                cache_write_5m_tokens, cache_write_1h_tokens, cost_nanodollars, thread_id, location_id, skill_id,
                occurred_at,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id,
                (SELECT source_id FROM source_item WHERE source_item.id = source_item_id) AS source_id
         FROM model_call, message WHERE message.id = message_id AND withdrawn = 0",
    ),
    (
        "tool_call",
        "SELECT tool_call.id, message_id, tool_id, descriptor_id, started_at, tool_call.ended_at, outcome,
                result_bytes, timing_source = 'exact' AS has_exact_start, thread_id, location_id,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id,
                (SELECT source_id FROM source_item WHERE source_item.id = message.source_item_id) AS source_id
         FROM tool_call, message WHERE message.id = message_id",
    ),
    (
        "compaction",
        "SELECT thread_id, external_id, occurred_at, tokens_before,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id
         FROM compaction",
    ),
    (
        "recorded_total",
        "SELECT session_id, source_item_id, source_position, model_id, latest_message_at, cost_nanodollars
         FROM recorded_total",
    ),
];

type Rows = Vec<Vec<String>>;

fn rows_in_sqlite(connection: &rusqlite::Connection, query: &str) -> (Vec<String>, Rows) {
    let mut statement = connection.prepare(query).unwrap();
    let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let rows = statement
        .query_map([], |row| {
            (0..columns.len())
                .map(|column| {
                    use rusqlite::types::Value;
                    Ok(match row.get(column)? {
                        Value::Null => "NULL".to_owned(),
                        Value::Integer(value) => value.to_string(),
                        Value::Text(value) => format!("'{value}'"),
                        other => panic!("{other:?}"),
                    })
                })
                .collect()
        })
        .unwrap();
    let mut rows: Rows = rows.collect::<Result<_, _>>().unwrap();
    rows.sort();
    (columns, rows)
}

fn rows_in_copy(copy: &Connection, query: &str) -> Rows {
    let mut statement = copy.prepare(query).unwrap();
    let mut found = statement.query([]).unwrap();
    let mut rows = Rows::new();
    while let Some(row) = found.next().unwrap() {
        let columns = row.as_ref().column_count();
        rows.push(
            (0..columns)
                .map(|column| {
                    use duckdb::types::Value;
                    match row.get(column).unwrap() {
                        Value::Null => "NULL".to_owned(),
                        Value::Boolean(value) => i64::from(value).to_string(),
                        Value::BigInt(value) => value.to_string(),
                        Value::Text(value) => format!("'{value}'"),
                        other => panic!("{other:?}"),
                    }
                })
                .collect(),
        );
    }
    rows.sort();
    rows
}

fn names_in_copy(copy: &Connection, query: &str) -> Vec<String> {
    let mut statement = copy.prepare(query).unwrap();
    let names = statement.query_map([], |row| row.get(0)).unwrap();
    names.collect::<Result<_, _>>().unwrap()
}

/// A store and the place for its copy, both in a temporary folder.
struct Fixture {
    folder: TempDir,
    store: Store,
}

impl Fixture {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::open(folder.path().join("store.db")).unwrap();
        let mut fixture = Self { folder, store };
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
        for (table, query) in FACTS {
            let (columns, expected) = rows_in_sqlite(&database, query);
            let copied = rows_in_copy(
                &replica.connection,
                &format!("SELECT {} FROM {table}", columns.join(", ")),
            );
            assert_eq!(copied, expected, "{table} {columns:?}");
        }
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

#[test]
fn named_time_zone_follows_clock_changes() -> duckdb::Result<()> {
    let connection = Connection::open_in_memory_with_flags(config()?)?;
    connection.execute_batch("SET TimeZone = 'UTC';")?;

    let local_times = connection
        .prepare(
            "SELECT strftime(timezone('Europe/London', instant), '%Y-%m-%d %H:%M')
             FROM (VALUES
                 (TIMESTAMPTZ '2026-03-28 23:30:00+00'),
                 (TIMESTAMPTZ '2026-03-29 23:30:00+00'),
                 (TIMESTAMPTZ '2026-10-24 23:30:00+00'),
                 (TIMESTAMPTZ '2026-10-25 23:30:00+00')
             ) AS events(instant)
             ORDER BY instant",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<duckdb::Result<Vec<String>>>()?;

    assert_eq!(
        local_times,
        [
            "2026-03-28 23:30",
            "2026-03-30 00:30",
            "2026-10-25 00:30",
            "2026-10-25 23:30",
        ]
    );
    Ok(())
}
