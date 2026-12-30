use duckdb::Connection;

/// Each table of the copy, read straight from SQLite's own tables. The names are those of the copy's columns.
pub const FACTS: &[(&str, &str)] = &[
    ("source", "SELECT id, name FROM source"),
    ("project", "SELECT id, root_path, host, display_name FROM project"),
    ("model", "SELECT id, nullif(name, '') AS name FROM model"),
    ("tool", "SELECT id, name, kind, mcp_server FROM tool"),
    ("descriptor", "SELECT id, value FROM descriptor"),
    ("location", "SELECT id, host, branch, worktree FROM location"),
    (
        "session",
        "SELECT id, agent_type, external_id, project_id, title, first_event_at, last_event_at FROM session",
    ),
    (
        "thread",
        "SELECT id, session_id, external_id, length(external_id) = 0 AS is_main, subagent_type, parent_thread_id FROM thread",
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
        "SELECT id, thread_id, turn_id, location_id, skill_id, occurred_at, ended_at,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id,
                (SELECT source_id FROM source_item WHERE source_item.id = source_item_id) AS source_id
         FROM message WHERE purpose IS NULL",
    ),
    (
        "model_call",
        "SELECT message_id, position, model_id, input_tokens, output_tokens, thinking_tokens, cache_read_tokens,
                cache_write_5m_tokens, cache_write_1h_tokens, cost_nanodollars, thread_id, location_id, skill_id,
                occurred_at, purpose IS NULL AND kind = 'message' AS is_step_of_message,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id,
                (SELECT source_id FROM source_item WHERE source_item.id = source_item_id) AS source_id
         FROM model_call, message WHERE message.id = message_id AND withdrawn = 0",
    ),
    (
        "tool_call",
        "SELECT tool_call.id, tool_call.external_id, message_id, tool_id, descriptor_id, started_at,
                tool_call.ended_at, outcome, result_bytes, timing_source = 'exact' AS has_exact_start, thread_id, turn_id, location_id,
                skill_id,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id,
                (SELECT source_id FROM source_item WHERE source_item.id = message.source_item_id) AS source_id
         FROM tool_call, message WHERE message.id = message_id",
    ),
    (
        "compaction",
        "SELECT thread_id, external_id, occurred_at, triggered_by, tokens_before, tokens_after,
                (SELECT session_id FROM thread WHERE thread.id = thread_id) AS session_id
         FROM compaction",
    ),
    (
        "recorded_total",
        "SELECT session_id, source_item_id, source_position, model_id, latest_message_at, cost_nanodollars
         FROM recorded_total",
    ),
];

pub type Rows = Vec<Vec<String>>;

pub fn rows_in_sqlite(connection: &rusqlite::Connection, query: &str) -> (Vec<String>, Rows) {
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

pub fn rows_in_copy(copy: &Connection, query: &str) -> Rows {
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

/// Compares every row of every table.
#[track_caller]
pub fn assert_same_facts(database: &rusqlite::Connection, copy: &Connection) {
    for (table, query) in FACTS {
        let (columns, expected) = rows_in_sqlite(database, query);
        let copied = rows_in_copy(copy, &format!("SELECT {} FROM {table}", columns.join(", ")));
        assert!(
            copied == expected,
            "{table} {columns:?} has {} rows instead of {}. Only in the copy: {:?}. Only in SQLite: {:?}.",
            copied.len(),
            expected.len(),
            first_missing(&copied, &expected),
            first_missing(&expected, &copied),
        );
    }
}

fn first_missing<'a>(rows: &'a Rows, sorted: &Rows) -> Vec<&'a Vec<String>> {
    let is_missing = |row: &&Vec<String>| sorted.binary_search(row).is_err();
    rows.iter().filter(is_missing).take(3).collect()
}
