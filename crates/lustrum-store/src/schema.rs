use std::cmp::Ordering;

use rusqlite::Connection;
use rusqlite_migration::{Error as MigrationError, M, Migrations};

use crate::{OpenError, ReadError};

const APPLICATION_ID: i32 = 0x4C73_7472;
const SCRIPTS: &[&str] = &[
    include_str!("../migrations/0001_initial.sql"),
    include_str!("../migrations/0002_start_of_recorded_totals.sql"),
];
const SUPPORTED_VERSION: u32 = SCRIPTS.len() as u32;

fn migrations<'a>(scripts: &[&'a str]) -> Migrations<'a> {
    Migrations::new(scripts.iter().map(|script| M::up(script).foreign_key_check()).collect())
}

pub fn version(connection: &Connection) -> rusqlite::Result<u32> {
    connection.pragma_query_value(None, "user_version", |row| row.get(0))
}

pub fn migrate(connection: &mut Connection) -> Result<(), OpenError> {
    migrate_with(connection, &migrations(SCRIPTS))
}

fn migrate_with(connection: &mut Connection, migrations: &Migrations<'_>) -> Result<(), OpenError> {
    // Dropping a table that is being rebuilt counts as deleting its rows, which other tables refer to.
    connection.pragma_update(None, "foreign_keys", false)?;
    migrations.to_latest(connection).map_err(without_sql)?;
    connection.pragma_update(None, "foreign_keys", true)?;
    Ok(())
}

fn without_sql(error: MigrationError) -> MigrationError {
    match error {
        MigrationError::RusqliteError { err, .. } => match err {
            rusqlite::Error::SqlInputError { error, .. } => rusqlite::Error::SqliteFailure(error, None).into(),
            err => err.into(),
        },
        other => other,
    }
}

pub fn refuse_foreign(connection: &Connection) -> Result<(), OpenError> {
    let (application_id, is_blank): (i32, bool) = connection.query_row(
        "SELECT application_id,
                application_id = 0 AND user_version = 0 AND NOT EXISTS (SELECT 1 FROM sqlite_schema)
         FROM pragma_application_id, pragma_user_version",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if application_id == APPLICATION_ID || is_blank {
        Ok(())
    } else {
        Err(OpenError::NotLustrum)
    }
}

pub fn refuse_newer(connection: &Connection) -> Result<(), OpenError> {
    let found = version(connection)?;
    if found > SUPPORTED_VERSION {
        return Err(OpenError::NewerSchema {
            found,
            supported: SUPPORTED_VERSION,
        });
    }
    Ok(())
}

pub fn refuse_older(connection: &Connection) -> Result<(), OpenError> {
    let found = version(connection)?;
    if found < SUPPORTED_VERSION {
        return Err(OpenError::OlderSchema {
            found,
            supported: SUPPORTED_VERSION,
        });
    }
    Ok(())
}

pub fn refuse_unsupported(found: u32) -> Result<(), ReadError> {
    let supported = SUPPORTED_VERSION;
    match found.cmp(&supported) {
        Ordering::Less => Err(ReadError::OlderSchema { found, supported }),
        Ordering::Equal => Ok(()),
        Ordering::Greater => Err(ReadError::NewerSchema { found, supported }),
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::{ErrorCode, Result, types::Value};
    use sha2::{Digest, Sha256};

    use super::*;

    const FACTS: &str = "
        INSERT INTO source VALUES (1, 1, 'work', '/home/sam/agent', 'agent-a', 'auto', 'online');
        INSERT INTO source_item VALUES (1, 1, 1, 'item-1', x'00ff', 1, 1, 0);
        INSERT INTO project VALUES (1, 1, '/home/sam/shop', '', 'shop', 1);
        INSERT INTO model VALUES (1, 1, 'model-a');
        INSERT INTO tool VALUES (1, 1, 'Shell', 'shell', NULL, 1);
        INSERT INTO descriptor VALUES (1, 1, 'cargo build');
        INSERT INTO location VALUES (1, 1, '', '/home/sam/shop', 'main', NULL, 1);
        INSERT INTO price (id, change_number, model_id, starts_at, origin,
                           input_nanodollars_per_million, output_nanodollars_per_million)
            VALUES (1, 1, 1, 0, 'bundled', 3000000000, 15000000000);
        INSERT INTO price_multiplier VALUES (1, 'speed', 'fast', 1, 6000000, 0);
        INSERT INTO session (id, change_number, agent_type, external_id, project_id)
            VALUES (1, 1, 'agent-a', 'session-1', 1);
        INSERT INTO session_part VALUES (1, 1, 1, 1, 0, 1000, 9000, 1, NULL, NULL, NULL, NULL);
        INSERT INTO thread (id, change_number, session_id, external_id) VALUES (1, 1, 1, '');
        INSERT INTO turn VALUES (1, 1, 1, 'turn-1', 1000, 'person', 1);
        INSERT INTO turn_span VALUES (1, 'span-1', 1, 9000, 8000, 1);
        INSERT INTO message VALUES (1, 1, 'message-1', 1, 1, 1, 2000, 2500, 'tool_use', NULL, NULL, 1200, 1, 0, 0, 1, NULL, NULL);
        INSERT INTO model_call VALUES (1, 0, 1, 'message', 1, NULL, NULL, 0, 200, 50, 10, 1000, 0, 0, 1350000, 1, 0);
        INSERT INTO tool_call VALUES
            (1, 1, 'call-1', 1, 1, 1, 2000, 2000, 5000, 'derived', 'succeeded', 40, 900, 1, 512, 1, 1);
        INSERT INTO compaction VALUES (1, 'compaction-1', 1, 8000, 'auto', 150000, 20000, 3000, 1);
        INSERT INTO skipped VALUES (1, 'unknown_type', 'record', 'pear', 2, 4096);
        INSERT INTO recorded_total VALUES (1, 1, 4096, 1, 1, 2000, 0, 200, 50, 10, 1000, 0, 0, 0, 1350000, 1500);
    ";

    fn database_with_facts() -> Connection {
        let mut connection = Connection::open_in_memory().unwrap();
        migrate(&mut connection).unwrap();
        connection.execute_batch(FACTS).unwrap();
        connection
    }

    fn names(connection: &Connection, query: &str) -> Vec<String> {
        connection
            .prepare(query)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap()
    }

    #[track_caller]
    fn assert_rejected(connection: &Connection, statement: &str) {
        let error = connection.execute(statement, []).expect_err(statement);
        assert_eq!(
            error.sqlite_error_code(),
            Some(ErrorCode::ConstraintViolation),
            "{statement}: {error}"
        );
    }

    #[test]
    fn migrations_are_valid() {
        migrations(SCRIPTS).validate().unwrap();
    }

    #[test]
    fn migrations_that_databases_already_have_are_never_edited() {
        const DIGESTS: &[&str] = &[
            "c217c41209420d795a8b13905e3b027301ab1be18b9ecce835e4258033f364f3",
            "f89aea92d0e4c4195e808ff036cf0c432c0eaab83da06c0cd134669aadd6085b",
        ];

        let digest = |script: &&str| -> String {
            let bytes = Sha256::digest(script);
            bytes.iter().map(|byte| format!("{byte:02x}")).collect()
        };
        let digests: Vec<_> = SCRIPTS.iter().map(digest).collect();

        assert_eq!(digests, DIGESTS, "change the schema with a new migration");
    }

    #[test]
    fn a_database_of_schema_1_keeps_everything_when_it_is_migrated() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.execute_batch(SCRIPTS[0]).unwrap();
        connection
            .execute_batch(include_str!("../migrations/fixtures/schema_1.sql"))
            .unwrap();
        assert_eq!(version(&connection).unwrap(), 1);
        let tables = names(&connection, "SELECT name FROM sqlite_schema WHERE type = 'table'");
        let columns = |connection: &Connection, table: &String| -> String {
            let columns = format!("SELECT name FROM pragma_table_info('{table}')");
            names(connection, &columns).join(", ")
        };
        let columns: Vec<_> = tables.iter().map(|table| columns(&connection, table)).collect();
        let rows = |connection: &Connection| -> Vec<Vec<Vec<Value>>> {
            let tables = tables.iter().zip(&columns);
            let queries = tables.map(|(table, columns)| format!("SELECT {columns} FROM {table}"));
            let rows_of = |query: String| {
                let mut statement = connection.prepare(&query).unwrap();
                let width = statement.column_count();
                let rows = statement.query_map([], |row| (0..width).map(|index| row.get(index)).collect());
                rows.unwrap().map(std::result::Result::unwrap).collect()
            };
            queries.map(rows_of).collect()
        };
        let before = rows(&connection);
        for (table, rows) in tables.iter().zip(&before) {
            assert!(!rows.is_empty(), "{table}");
        }

        migrate(&mut connection).unwrap();

        assert_eq!(version(&connection).unwrap(), SUPPORTED_VERSION);
        assert_eq!(rows(&connection), before);
        let unknown = names(
            &connection,
            "SELECT 'unknown' FROM recorded_total WHERE starts_at IS NULL",
        );
        assert_eq!(unknown.len(), 6);
    }

    #[test]
    fn every_table_is_strict() {
        let connection = database_with_facts();
        let loose = names(
            &connection,
            "SELECT name FROM pragma_table_list
             WHERE schema = 'main' AND name NOT LIKE 'sqlite_%' AND NOT strict",
        );
        assert_eq!(loose, [] as [&str; 0]);
    }

    #[test]
    fn every_table_that_others_copy_has_a_change_number() {
        let connection = database_with_facts();
        let without = names(
            &connection,
            "SELECT name FROM sqlite_schema AS tables
             WHERE type = 'table' AND NOT EXISTS (
                 SELECT 1 FROM pragma_table_info(tables.name)
                 WHERE name = 'change_number' AND \"notnull\"
             )",
        );
        assert_eq!(
            without,
            [
                "meta",
                "write_run",
                "price_check",
                "skipped_price",
                "session_part",
                "skipped"
            ]
        );
    }

    #[test]
    fn changes_are_found_by_index_in_every_table_that_grows() {
        let connection = database_with_facts();
        let scanned: Vec<_> = names(
            &connection,
            "SELECT tables.name FROM sqlite_schema AS tables, pragma_table_info(tables.name) AS columns
             WHERE tables.type = 'table' AND columns.name = 'change_number' ORDER BY tables.name",
        )
        .into_iter()
        .filter(|table| {
            let plan: String = connection
                .query_row(
                    &format!("EXPLAIN QUERY PLAN SELECT * FROM {table} WHERE change_number > 1"),
                    [],
                    |row| row.get("detail"),
                )
                .unwrap();
            !plan.starts_with("SEARCH")
        })
        .collect();
        assert_eq!(
            scanned,
            ["model", "price", "price_multiplier", "project", "source", "tool"]
        );
    }

    #[test]
    fn natural_keys_are_unique() {
        let connection = database_with_facts();
        for statement in [
            "INSERT INTO source SELECT NULL, 2, name, 'elsewhere', agent_type, mode, state FROM source",
            "INSERT INTO source_item SELECT NULL, 2, source_id, name, NULL, 1, 2, 1 FROM source_item",
            "INSERT INTO project SELECT NULL, 2, root_path, host, 'other', 1 FROM project",
            "INSERT INTO model SELECT NULL, 2, name FROM model",
            "INSERT INTO tool SELECT NULL, 2, name, 'other', 'server', 1 FROM tool",
            "INSERT INTO descriptor SELECT NULL, 2, value FROM descriptor",
            "INSERT INTO location SELECT NULL, 2, host, directory, branch, 'worktree', 1 FROM location",
            "INSERT INTO price (change_number, model_id, starts_at, origin,
                                input_nanodollars_per_million, output_nanodollars_per_million)
                 SELECT 2, model_id, starts_at, origin, 1, 1 FROM price",
            "INSERT INTO price_multiplier SELECT price_id, applies_to, value, 2, 1, 0 FROM price_multiplier",
            "INSERT INTO session (change_number, agent_type, external_id)
                 SELECT 2, agent_type, external_id FROM session",
            "INSERT INTO thread (change_number, session_id, external_id)
                 SELECT 2, session_id, external_id FROM thread",
            "INSERT INTO turn SELECT NULL, 2, thread_id, external_id, 5, NULL, 1 FROM turn",
            "INSERT INTO turn_span SELECT turn_id, external_id, 2, 5, 5, 1 FROM turn_span",
            "INSERT INTO message (change_number, external_id, thread_id, occurred_at, ended_at,
                                  source_item_id, source_position, last_source_position, reading)
                 SELECT 2, external_id, thread_id, 5, 5, source_item_id, 5, 5, 1 FROM message",
            "INSERT INTO model_call
                 SELECT message_id, position, 2, 'advisor', model_id, NULL, NULL, 0, 1, 1, 1, 1, 1, 1, NULL, NULL, 0
                 FROM model_call",
            "INSERT INTO tool_call (change_number, external_id) SELECT 2, external_id FROM tool_call",
            "INSERT INTO compaction SELECT thread_id, external_id, 2, 5, NULL, NULL, NULL, NULL, 1 FROM compaction",
            "INSERT INTO skipped SELECT source_item_id, reason, detail, name, 1, 1 FROM skipped",
            "INSERT INTO recorded_total
                 SELECT session_id, source_item_id, source_position, model_id, 2, NULL, 0, 0, 0, 0, 0, 0, 0, 0, NULL, NULL
                 FROM recorded_total",
        ] {
            assert_rejected(&connection, statement);
        }
    }

    #[test]
    fn references_to_missing_rows_are_rejected() {
        let connection = database_with_facts();
        let references: Vec<(String, String)> = connection
            .prepare(
                "SELECT tables.name, keys.\"from\"
                 FROM sqlite_schema AS tables, pragma_foreign_key_list(tables.name) AS keys
                 WHERE tables.type = 'table'",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_>>()
            .unwrap();

        assert!(!references.is_empty());
        for (table, column) in references {
            assert_rejected(&connection, &format!("UPDATE {table} SET {column} = 999"));
        }
    }

    #[test]
    fn contradictory_facts_are_rejected() {
        let connection = database_with_facts();
        for statement in [
            "UPDATE model_call SET cost_nanodollars = NULL",
            "UPDATE model_call SET price_id = NULL",
            "UPDATE model_call SET model_id = NULL",
            "UPDATE model_call SET kind = 'other'",
            "UPDATE tool_call SET message_id = NULL",
            "UPDATE tool_call SET called_at = NULL",
            "UPDATE model_call SET withdrawn = 2",
            "UPDATE session_part SET holds_main_thread = 2",
            "UPDATE tool_call SET timing_source = NULL",
            "UPDATE tool_call SET timing_source = 'guessed'",
            "UPDATE tool_call SET outcome = 'other'",
            "UPDATE tool_call SET source_position = NULL",
            "UPDATE price SET origin = 'other'",
            "UPDATE price SET long_context_threshold_tokens = 200000",
            "UPDATE source SET mode = 'other'",
            "UPDATE source SET state = 'other'",
            "UPDATE tool SET kind = 'guessed'",
            "UPDATE turn SET started_by = 'other'",
            "UPDATE skipped SET reason = 'other'",
            "UPDATE skipped SET reason = 'malformed'",
            "UPDATE message SET purpose = 'guessed', turn_id = NULL",
            "UPDATE message SET purpose = 'compaction'",
            "UPDATE message SET request_turn = 'turn-1'",
        ] {
            assert_rejected(&connection, statement);
        }
    }

    #[test]
    fn unpriced_and_incomplete_facts_are_accepted() {
        let connection = database_with_facts();
        connection
            .execute_batch(
                "UPDATE model_call SET cost_nanodollars = NULL, price_id = NULL;
                 UPDATE model_call SET model_id = NULL;
                 INSERT INTO tool_call (id, change_number, external_id, ended_at, outcome, result_bytes)
                     VALUES (2, 2, 'result-before-call', 9000, 'denied', 12);
                 INSERT INTO tool_call (id, change_number, external_id, message_id, tool_id, called_at, started_at,
                                        timing_source)
                     VALUES (3, 2, 'unfinished', 1, 1, 2000, 2000, 'exact');
                 INSERT INTO tool_call (id, change_number, external_id) VALUES (4, 2, 'spawning-call');
                 INSERT INTO thread (change_number, session_id, external_id) VALUES (2, 1, 'no-known-parent');
                 INSERT INTO thread (change_number, session_id, external_id, spawning_tool_call_id)
                     VALUES (2, 1, 'call-not-seen-yet', 4);
                 INSERT INTO message (change_number, external_id, thread_id, occurred_at, ended_at, source_item_id,
                                      source_position, last_source_position, reading, purpose, request_turn)
                     VALUES (2, 'request-1', 1, 2000, 2500, 1, 0, 0, 1, 'other', 'turn-not-seen-yet');
                 INSERT INTO session (change_number, agent_type, external_id) VALUES (2, 'agent-a', 'only-an-id');",
            )
            .unwrap();
    }

    #[test]
    fn the_same_path_on_another_host_is_another_location() {
        let connection = database_with_facts();
        connection
            .execute(
                "INSERT INTO location SELECT NULL, 2, 'other-host', directory, branch, NULL, 1 FROM location",
                [],
            )
            .unwrap();
    }

    #[test]
    fn the_current_total_is_the_newest_record_and_older_ones_are_kept() {
        let connection = database_with_facts();
        connection
            .execute_batch(
                "INSERT INTO model VALUES (2, 2, 'model-b');
                 INSERT INTO recorded_total VALUES
                     (1, 1, 8192, 1, 2, 2000, 0, 250, 55, NULL, 1000, 0, NULL, NULL, 1400000, 1500),
                     (1, 1, 8192, 2, 2, 2000, 0, 300, 60, NULL, 1000, 70, NULL, NULL, 1500000, 1500),
                     (1, 1, 12288, 2, 2, 2500, 0, 400, 70, NULL, 1000, 70, NULL, NULL, 1600000, 1500),
                     (1, 1, 16384, 1, 2, NULL, 0, 1, 1, NULL, 0, 0, NULL, NULL, 100, NULL);",
            )
            .unwrap();

        let current = names(
            &connection,
            "SELECT model.name || ' ' || input_tokens FROM recorded_total JOIN model ON model.id = model_id
             WHERE (session_id, source_item_id, source_position) = (
                 SELECT session_id, source_item_id, source_position FROM recorded_total
                 WHERE session_id = 1 ORDER BY latest_message_at DESC, source_position DESC LIMIT 1
             )",
        );

        assert_eq!(current, ["model-b 400"]);
        assert_eq!(
            names(
                &connection,
                "SELECT source_position || ' ' || input_tokens FROM recorded_total WHERE model_id = 1
                 ORDER BY source_position"
            ),
            ["4096 200", "8192 250", "16384 1"]
        );
    }

    #[test]
    fn a_later_migration_can_rebuild_a_table_that_others_refer_to() {
        let mut connection = database_with_facts();
        let rebuild = "CREATE TABLE rebuilt (
                           id INTEGER PRIMARY KEY, change_number INTEGER NOT NULL, name TEXT NOT NULL UNIQUE
                       ) STRICT;
                       INSERT INTO rebuilt SELECT * FROM model;
                       DROP TABLE model;
                       ALTER TABLE rebuilt RENAME TO model;";

        migrate_with(&mut connection, &migrations(&[SCRIPTS, &[rebuild]].concat())).unwrap();

        assert_eq!(version(&connection).unwrap(), SUPPORTED_VERSION + 1);
        assert_rejected(&connection, "UPDATE message SET thread_id = 999");
        assert_rejected(&connection, "DELETE FROM model");
    }

    #[test]
    fn a_later_migration_that_breaks_a_reference_is_refused() {
        let mut connection = database_with_facts();

        let error = migrate_with(&mut connection, &migrations(&[SCRIPTS, &["DELETE FROM tool"]].concat())).unwrap_err();

        assert!(matches!(
            error,
            OpenError::Migration(MigrationError::ForeignKeyCheck(_))
        ));
        assert_eq!(version(&connection).unwrap(), SUPPORTED_VERSION);
        assert_eq!(names(&connection, "SELECT name FROM tool"), ["Shell"]);
    }

    #[test]
    fn a_statement_that_fails_in_a_migration_is_left_out_of_the_error() {
        let mut connection = database_with_facts();
        let clash = "CREATE TABLE model (secret TEXT);";

        let error = migrate_with(&mut connection, &migrations(&[SCRIPTS, &[clash]].concat())).unwrap_err();

        let OpenError::Migration(source) = &error else {
            panic!("{error:?}");
        };
        assert!(matches!(source, MigrationError::RusqliteError { .. }));
        for text in [format!("{error:?}"), source.to_string()] {
            assert!(!text.contains("CREATE") && !text.contains("secret"), "{text}");
        }
    }

    #[test]
    fn a_full_disk_while_migrating_is_a_migration_error_and_leaves_nothing_behind() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection.pragma_update(None, "max_page_count", 5).unwrap();

        let error = migrate(&mut connection).unwrap_err();

        let OpenError::Migration(source) = error else {
            panic!("{error:?}");
        };
        assert!(matches!(&source, MigrationError::RusqliteError { err, .. }
            if err.sqlite_error_code() == Some(ErrorCode::DiskFull)));
        assert!(!source.to_string().contains("CREATE"));
        assert_eq!(names(&connection, "SELECT name FROM sqlite_schema"), [] as [&str; 0]);
        refuse_foreign(&connection).unwrap();
    }
}
