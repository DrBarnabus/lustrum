use std::ops::Range;

use duckdb::Connection;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Compaction {
    pub occurred_at: Timestamp,
    pub tokens_before: Option<u64>,
}

rows! {
    /// A compaction, or the first or last record of a message in the same thread.
    struct Row {
        thread_id: i64,
        moment: i64,
        is_compaction: bool,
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
    let has_work_without_message = selection.has_work_without_message(connection)?;
    let mut compactions = Vec::new();
    let mut add = |thread: &[Row]| {
        for (row, owner) in thread.iter().zip(owners(thread.iter().map(Row::message))) {
            if row.is_compaction && owner.map_or(has_work_without_message, |message| message.passes_filter) {
                compactions.push(Compaction {
                    occurred_at: row.moment,
                    tokens_before: row.tokens_before,
                });
            }
        }
    };
    let mut thread: Vec<Row> = Vec::new();
    rows::read(
        &mut connection.prepare(&query(selection))?,
        [range.start, range.end],
        |row: Row| {
            if thread.last().is_some_and(|last| last.thread_id != row.thread_id) {
                add(&thread);
                thread.clear();
            }
            thread.push(row);
        },
    )?;
    add(&thread);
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
             SELECT session_id, thread_id, occurred_at AS moment, tokens_before::UBIGINT AS tokens_before
             FROM compaction WHERE occurred_at >= $1 AND occurred_at < $2 {}
         ),
         strand AS (SELECT DISTINCT session_id, thread_id, 0 AS strand_turn_id, false AS is_main FROM compacted)
         {messages},
         record AS (
             SELECT *, true AS compacts, NULL::BOOLEAN AS is_first_record, NULL::BIGINT AS message_id,
                    NULL::BIGINT AS location_id, NULL::BIGINT AS skill_id, NULL::BOOLEAN AS passes_filter
             FROM compacted
             {records}
         )
         SELECT thread_id, moment, coalesce(compacts, false) AS is_compaction, tokens_before, message_id,
                location_id, skill_id, passes_filter
         FROM record ORDER BY thread_id, moment, is_compaction, is_first_record, message_id",
        selection.of_sessions()
    )
}
