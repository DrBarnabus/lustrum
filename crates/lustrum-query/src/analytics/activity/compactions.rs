use std::ops::Range;

use duckdb::{Connection, params, types::Value};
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
    pub triggered_by: Option<String>,
    pub tokens_before: Option<u64>,
    pub tokens_after: Option<u64>,
    /// Whether its thread, its hour and the message that it belongs to do.
    pub passes_filter: bool,
}

rows! {
    /// A compaction, or the first or last record of a message in the same thread. A compaction passes here if its thread
    /// does.
    struct Row {
        session_id: i64,
        thread_id: i64,
        moment: i64,
        external_id: Option<String>,
        triggered_by: Option<String>,
        tokens_before: Option<u64>,
        tokens_after: Option<u64>,
        message_id: Option<i64>,
        location_id: Option<i64>,
        skill_id: Option<i64>,
        passes_filter: bool,
    }
}

impl Row {
    fn message(&self) -> Option<Message> {
        self.message_id.map(|id| Message {
            id,
            location_id: self.location_id,
            skill_id: self.skill_id,
            passes_filter: self.passes_filter,
        })
    }
}

/// The compactions within a range, and all of `sessions`. Both only of sessions that pass, as `sessions` must be.
pub fn compactions(
    connection: &Connection,
    selection: &Selection,
    range: &Range<Timestamp>,
    sessions: Value,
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
                triggered_by: row.triggered_by,
                tokens_before: row.tokens_before,
                tokens_after: row.tokens_after,
                passes_filter: row.passes_filter
                    && selection.is_in_hours(row.moment)
                    && owner.map_or(has_work_without_message, |message| message.passes_filter),
            });
        }
    };
    let mut thread: Vec<Row> = Vec::new();
    rows::read(
        &mut connection.prepare(&query(selection))?,
        params![range.start, range.end, sessions],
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

fn query(selection: &Selection) -> String {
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
             SELECT session_id, thread_id, external_id, occurred_at AS moment, triggered_by,
                    tokens_before::UBIGINT AS tokens_before, tokens_after::UBIGINT AS tokens_after,
                    (true {}) AS passes_filter
             FROM compaction
             WHERE (occurred_at >= $1 AND occurred_at < $2 {}) OR session_id IN (SELECT unnest($3::BIGINT[]))
         ),
         strand AS (SELECT DISTINCT session_id, thread_id, 0 AS strand_turn_id, false AS is_main FROM compacted)
         {messages},
         record AS (
             SELECT *, NULL::BOOLEAN AS is_first_record, NULL::BIGINT AS message_id,
                    NULL::BIGINT AS location_id, NULL::BIGINT AS skill_id
             FROM compacted
             {records}
         )
         SELECT session_id, thread_id, moment, external_id, triggered_by, tokens_before, tokens_after, message_id,
                location_id, skill_id, passes_filter
         FROM record
         ORDER BY thread_id, moment, external_id IS NOT NULL, is_first_record, message_id",
        selection.of_threads(),
        selection.of_sessions()
    )
}
