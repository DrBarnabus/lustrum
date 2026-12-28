use std::ops::Range;

use duckdb::{Connection, Params, types::Value};
use lustrum_model::{Timestamp, activity::owners};

use super::{
    Message,
    events::{filtered_messages, of_strand},
};
use crate::{
    QueryError,
    analytics::selection::Selection,
    rows::{self, rows},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compaction {
    pub session_id: i64,
    pub thread_id: i64,
    pub external_id: String,
    pub occurred_at: Timestamp,
    pub tokens_before: Option<u64>,
    /// Whether the message that it belongs to does.
    pub passes_filter: bool,
}

rows! {
    /// A compaction, or the first or last record of a message in the same thread.
    struct Row {
        session_id: i64,
        thread_id: i64,
        moment: i64,
        external_id: Option<String>,
        tokens_before: Option<u64>,
        message_id: Option<i64>,
        location_id: Option<i64>,
        skill_id: Option<i64>,
        passes_filter: Option<bool>,
    }
}

impl Row {
    fn message(&self) -> Option<Message> {
        self.message_id.map(|id| Message {
            id,
            location_id: self.location_id,
            skill_id: self.skill_id,
            passes_filter: self.passes_filter.unwrap_or(false),
        })
    }
}

/// The compactions within a range that belong to a message which passes the filter.
pub fn compactions(
    connection: &Connection,
    selection: &Selection,
    range: &Range<Timestamp>,
) -> Result<Vec<Compaction>, QueryError> {
    let within = format!("occurred_at >= $1 AND occurred_at < $2 {}", selection.of_sessions());
    let mut compactions = read(connection, selection, &within, [range.start, range.end])?;
    compactions.retain(|compaction| compaction.passes_filter);
    Ok(compactions)
}

/// Every compaction of these sessions, which must be ones that pass.
pub fn compactions_of(
    connection: &Connection,
    selection: &Selection,
    sessions: Value,
) -> Result<Vec<Compaction>, QueryError> {
    let of_sessions = "session_id IN (SELECT unnest($1::BIGINT[]))";
    read(connection, selection, of_sessions, [sessions])
}

fn read(
    connection: &Connection,
    selection: &Selection,
    condition: &str,
    params: impl Params,
) -> Result<Vec<Compaction>, QueryError> {
    let has_work_without_message = selection.has_work_without_message(connection)?;
    let mut compactions = Vec::new();
    let mut add = |thread: &mut Vec<Row>| {
        let owners: Vec<_> = owners(thread.iter().map(Row::message)).collect();
        for (row, owner) in thread.drain(..).zip(owners) {
            let Some(external_id) = row.external_id else {
                continue;
            };
            compactions.push(Compaction {
                session_id: row.session_id,
                thread_id: row.thread_id,
                external_id,
                occurred_at: row.moment,
                tokens_before: row.tokens_before,
                passes_filter: owner.map_or(has_work_without_message, |message| message.passes_filter),
            });
        }
    };
    let mut thread: Vec<Row> = Vec::new();
    rows::read(
        &mut connection.prepare(&query(selection, condition))?,
        params,
        |row: Row| {
            if thread.last().is_some_and(|last| last.thread_id != row.thread_id) {
                add(&mut thread);
            }
            thread.push(row);
        },
    )?;
    add(&mut thread);
    Ok(compactions)
}

/// The first and last record of each message of the threads in `strand`, from the messages in `filtered`.
fn message_records() -> String {
    format!(
        "SELECT strand.*, unnest([occurred_at, ended_at]) AS moment,
                unnest([true, occurred_at = ended_at]) AS is_first_record,
                message_id, location_id, skill_id, passes_filter
         FROM {}",
        of_strand("filtered")
    )
}

fn query(selection: &Selection, condition: &str) -> String {
    // Without a condition on messages, it makes no difference which one a compaction belongs to.
    let (messages, records) = if selection.is_of_messages() {
        (
            format!(", {}", filtered_messages(selection)),
            format!("UNION ALL BY NAME {}", message_records()),
        )
    } else {
        Default::default()
    };
    // A compaction doesn't say which turn it was in, so each thread is one strand here.
    format!(
        "WITH compacted AS (
             SELECT session_id, thread_id, external_id, occurred_at AS moment, tokens_before::UBIGINT AS tokens_before
             FROM compaction WHERE {condition}
         ),
         strand AS (SELECT DISTINCT session_id, thread_id, 0 AS strand_turn_id, false AS is_main FROM compacted)
         {messages},
         record AS (
             SELECT *, NULL::BOOLEAN AS is_first_record, NULL::BIGINT AS message_id,
                    NULL::BIGINT AS location_id, NULL::BIGINT AS skill_id, NULL::BOOLEAN AS passes_filter
             FROM compacted
             {records}
         )
         SELECT session_id, thread_id, moment, external_id, tokens_before, message_id, location_id, skill_id,
                passes_filter
         FROM record
         ORDER BY thread_id, moment, external_id IS NOT NULL, is_first_record, message_id"
    )
}
