use duckdb::{Appender, Connection, Transaction, arrow::array::ArrayRef};
use lustrum_store::{Snapshot, StoredRow, rows};

use crate::{
    ReplicaError,
    column::{Column, batch},
};

const ROWS_PER_BATCH: usize = if cfg!(test) { 3 } else { 16 * 1024 };

pub struct Table {
    pub name: &'static str,
    pub fill: fn(&Transaction<'_>, &Snapshot<'_>) -> Result<(), ReplicaError>,
    /// Returns how many rows it inserted.
    pub replace: fn(&Transaction<'_>, &Snapshot<'_>, i64) -> Result<usize, ReplicaError>,
    pub has_same_count: fn(&Connection, &Snapshot<'_>) -> Result<bool, ReplicaError>,
}

pub const TABLES: &[Table] = &[
    table::<rows::Source>(),
    table::<rows::Project>(),
    table::<rows::Model>(),
    table::<rows::Tool>(),
    table::<rows::Descriptor>(),
    table::<rows::Location>(),
    table::<rows::Session>(),
    table::<rows::Thread>(),
    table::<rows::Turn>(),
    table::<rows::TurnSpan>(),
    table::<rows::Message>(),
    table::<rows::ModelCall>(),
    table::<rows::ToolCall>(),
    table::<rows::Compaction>(),
    table::<rows::RecordedTotal>(),
];

const fn table<T: CopiedRow>() -> Table {
    Table {
        name: T::NAME,
        fill: fill::<T>,
        replace: replace::<T>,
        has_same_count: has_same_count::<T>,
    }
}

trait CopiedRow: StoredRow {
    const NAME: &'static str;
    const KEY: &'static [&'static str];
    const COLUMNS: &'static [&'static str];

    fn is_counted(&self) -> bool;
    /// One array for each of `COLUMNS`.
    fn columns(rows: &[Self]) -> Vec<ArrayRef>;
}

macro_rules! copied_rows {
    ($(
        $row:ident as $table:literal by ($($key:ident),*) $(if $is_counted:expr)? => { $($column:ident),* $(,)? }
    )*) => {$(
        impl CopiedRow for rows::$row {
            const NAME: &'static str = $table;
            const KEY: &'static [&'static str] = &[$(stringify!($key)),*];
            const COLUMNS: &'static [&'static str] = &[$(stringify!($column)),*];

            fn is_counted(&self) -> bool {
                let checks: &[fn(&Self) -> bool] = &[$($is_counted)?];
                checks.iter().all(|check| check(self))
            }

            fn columns(rows: &[Self]) -> Vec<ArrayRef> {
                vec![$(Column::array(rows.iter().map(|row| &row.$column))),*]
            }
        }
    )*};
}

copied_rows! {
    Source as "source" by (id) => { id, name }
    Project as "project" by (id) => { id, root_path, host, display_name }
    Model as "model" by (id) => { id, name }
    Tool as "tool" by (id) => { id, name, kind, mcp_server }
    Descriptor as "descriptor" by (id) => { id, value }
    Location as "location" by (id) => { id, host, branch, worktree }
    Session as "session" by (id) => {
        id, agent_type, external_id, project_id, title, first_event_at, last_event_at,
    }
    Thread as "thread" by (id) => { id, session_id, external_id, is_main, subagent_type, parent_thread_id }
    Turn as "turn" by (id) => { id, session_id, thread_id, started_at }
    TurnSpan as "turn_span" by (turn_id, external_id) => {
        turn_id, external_id, session_id, thread_id, ended_at, duration_ms,
    }
    Message as "message" by (id) => {
        id, session_id, thread_id, turn_id, location_id, source_id, skill_id, occurred_at, ended_at,
    }
    ModelCall as "model_call" by (message_id, position) if |call| !call.withdrawn => {
        message_id, position, session_id, thread_id, location_id, source_id, skill_id, occurred_at, is_step_of_message,
        model_id, input_tokens, output_tokens, thinking_tokens, cache_read_tokens, cache_write_5m_tokens,
        cache_write_1h_tokens, cost_nanodollars,
    }
    ToolCall as "tool_call" by (id) if |call| call.message_id.is_some() => {
        id, external_id, message_id, session_id, thread_id, turn_id, location_id, source_id, skill_id, tool_id,
        descriptor_id, started_at, has_exact_start, ended_at, outcome, result_bytes,
    }
    Compaction as "compaction" by (thread_id, external_id) => {
        thread_id, external_id, session_id, occurred_at, triggered_by, tokens_before, tokens_after,
    }
    RecordedTotal as "recorded_total" by (session_id, source_item_id, source_position, model_id) => {
        session_id, source_item_id, source_position, model_id, latest_message_at, cost_nanodollars,
    }
}

fn fill<T: CopiedRow>(copy: &Transaction<'_>, snapshot: &Snapshot<'_>) -> Result<(), ReplicaError> {
    let mut appender = copy.appender_with_columns(T::NAME, T::COLUMNS)?;
    let mut rows = Vec::new();
    snapshot.all(|row: T| {
        if row.is_counted() {
            rows.push(row);
        }
        if rows.len() == ROWS_PER_BATCH {
            appender.append_record_batch(batch(T::COLUMNS, T::columns(&rows))?)?;
            rows.clear();
        }
        Ok::<_, ReplicaError>(())
    })?;
    appender.append_record_batch(batch(T::COLUMNS, T::columns(&rows))?)?;
    Ok(appender.flush()?)
}

fn replace<T: CopiedRow>(copy: &Transaction<'_>, snapshot: &Snapshot<'_>, after: i64) -> Result<usize, ReplicaError> {
    if !stage::<T>(copy, snapshot, after)? {
        return Ok(0);
    }
    let (table, columns) = (T::NAME, T::COLUMNS.join(", "));
    copy.execute_batch(&format!("DELETE FROM {table} USING staged WHERE {}", same_key::<T>()))?;
    let insert = format!("INSERT INTO {table} ({columns}) SELECT {columns} FROM staged WHERE is_counted");
    Ok(copy.execute(&insert, [])?)
}

fn same_key<T: CopiedRow>() -> String {
    let conditions: Vec<_> = T::KEY
        .iter()
        .map(|column| format!("{}.{column} = staged.{column}", T::NAME))
        .collect();
    conditions.join(" AND ")
}

fn has_same_count<T: CopiedRow>(copy: &Connection, snapshot: &Snapshot<'_>) -> Result<bool, ReplicaError> {
    let Some(expected) = snapshot.count::<T>()? else {
        return Ok(true);
    };
    let query = format!("SELECT count(*) FROM {}", T::NAME);
    let copied: i64 = copy.query_row(&query, [], |row| row.get(0))?;
    Ok(copied == expected)
}

/// The temporary table `staged` holds these changes only if this returns `true`.
fn stage<T: CopiedRow>(copy: &Connection, snapshot: &Snapshot<'_>, after: i64) -> Result<bool, ReplicaError> {
    let mut staged = None;
    let mut rows: Vec<T> = Vec::new();
    snapshot.changed(after, |row| {
        rows.push(row);
        if rows.len() == ROWS_PER_BATCH {
            append_staged(copy, &mut staged, &rows)?;
            rows.clear();
        }
        Ok::<_, ReplicaError>(())
    })?;
    if !rows.is_empty() {
        append_staged(copy, &mut staged, &rows)?;
    }
    match staged {
        Some(mut appender) => {
            appender.flush()?;
            Ok(true)
        }
        None => Ok(false),
    }
}

fn append_staged<'a, 's, T: CopiedRow>(
    copy: &'a Connection,
    staged: &'s mut Option<Appender<'a>>,
    rows: &[T],
) -> Result<&'s mut Appender<'a>, ReplicaError> {
    let appender = match staged {
        Some(appender) => appender,
        None => {
            copy.execute_batch(&format!(
                "CREATE OR REPLACE TEMP TABLE staged AS SELECT {}, false AS is_counted FROM {} LIMIT 0",
                T::COLUMNS.join(", "),
                T::NAME
            ))?;
            staged.insert(copy.appender_to_catalog_and_db("staged", "temp", "main")?)
        }
    };
    let names: Vec<_> = T::COLUMNS.iter().copied().chain(["is_counted"]).collect();
    let mut columns = T::columns(rows);
    let is_counted: Vec<_> = rows.iter().map(T::is_counted).collect();
    columns.push(Column::array(is_counted.iter()));
    appender.append_record_batch(batch(&names, columns)?)?;
    Ok(appender)
}
