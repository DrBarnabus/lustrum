use std::ops::Range;

use duckdb::{Connection, params};
use lustrum_model::{Timestamp, ToolKind};

use super::strand::{Edge, Event, LONGEST_GAP_MS, Message};
use crate::{
    QueryError,
    analytics::selection::Selection,
    rows::{self, rows},
};

fn waits_for_others(kind: ToolKind) -> bool {
    match kind {
        ToolKind::Subagent => true,
        ToolKind::Question
        | ToolKind::Shell
        | ToolKind::FileRead
        | ToolKind::FileEdit
        | ToolKind::Search
        | ToolKind::Web
        | ToolKind::Mcp
        | ToolKind::Other => kind.waits_for_a_person(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strand {
    pub session_id: i64,
    pub thread_id: i64,
    /// 0 for a subagent, and for what a main thread does outside its turns.
    turn_id: i64,
}

rows! {
    struct EventRow {
        session_id: i64,
        thread_id: i64,
        turn_id: i64,
        moment: i64,
        starts_duration: Option<bool>,
        runs_until: Option<i64>,
        message_id: Option<i64>,
        location_id: Option<i64>,
        skill_id: Option<i64>,
        passes_filter: Option<bool>,
    }
}

impl EventRow {
    fn strand(&self) -> Strand {
        Strand {
            session_id: self.session_id,
            thread_id: self.thread_id,
            turn_id: self.turn_id,
        }
    }

    fn event(&self) -> Event {
        Event {
            at: self.moment,
            duration: self
                .starts_duration
                .map(|starts| if starts { Edge::Start } else { Edge::End }),
            runs_until: self.runs_until,
            message: self.message_id.map(|id| Message {
                id,
                location_id: self.location_id,
                skill_id: self.skill_id,
                passes_filter: self.passes_filter.unwrap_or(false),
            }),
        }
    }
}

/// Visits every strand that could have been working in the range, with all of its events in order. Each is read whole,
/// however little of it is in the range, because what fills a gap or owns some work can be any distance away.
pub fn read_strands(
    connection: &Connection,
    selection: &Selection,
    range: &Range<Timestamp>,
    mut visit: impl FnMut(Strand, &[Event]),
) -> Result<(), QueryError> {
    let mut statement = connection.prepare(&query(selection))?;
    let near = params![range.start - LONGEST_GAP_MS, range.end + LONGEST_GAP_MS];
    let mut current = None;
    let mut events = Vec::new();
    rows::read(&mut statement, near, |row: EventRow| {
        let strand = row.strand();
        if current != Some(strand) {
            if let Some(finished) = current.replace(strand) {
                visit(finished, &events);
            }
            events.clear();
        }
        events.push(row.event());
    })?;
    if let Some(last) = current {
        visit(last, &events);
    }
    Ok(())
}

fn of_strand(table: &str) -> String {
    format!(
        "{table} JOIN strand ON strand.thread_id = {table}.thread_id
         AND strand.turn_id = CASE WHEN is_main THEN coalesce({table}.turn_id, 0) ELSE 0 END"
    )
}

/// The first and last record of each message of the strands in `strand`, from the messages in `filtered`.
pub fn message_records() -> String {
    format!(
        "SELECT strand.*, unnest([occurred_at, ended_at]) AS moment,
                unnest([true, occurred_at = ended_at]) AS is_first_record,
                ended_at AS runs_until, message_id, location_id, skill_id, passes_filter
         FROM {}",
        of_strand("filtered")
    )
}

/// Expressions that find out which messages pass the filter. Only the calls of the threads in `strand` are looked at.
pub fn filtered_messages(selection: &Selection) -> String {
    // Unless `strand_call` is materialised, DuckDB filters every call there is by its model before its thread.
    format!(
        "strand_call AS MATERIALIZED (
             SELECT message_id, model_id FROM model_call WHERE thread_id IN (SELECT thread_id FROM strand)
         ),
         filtered AS (
             SELECT *, (true {} {}) AS passes_filter
             FROM (SELECT *, id AS message_id FROM message)
         )",
        selection.of_facts(),
        selection.of_messages("strand_call"),
    )
}

fn query(selection: &Selection) -> String {
    let waiting_kinds: Vec<_> = ToolKind::ALL
        .iter()
        .filter(|&&kind| waits_for_others(kind))
        .map(|kind| format!("'{}'", kind.name()))
        .collect();
    // Of the records at one moment, a message's first comes last, so that what follows belongs to it.
    format!(
        "WITH near AS (
             SELECT thread_id, turn_id FROM turn_span WHERE ended_at >= $1 AND ended_at - duration_ms <= $2
             UNION ALL
             SELECT thread_id, turn_id FROM message WHERE ended_at >= $1 AND occurred_at <= $2
             UNION ALL
             SELECT thread_id, turn_id FROM tool_call WHERE (started_at >= $1 OR ended_at >= $1) AND started_at <= $2
             UNION ALL
             SELECT thread_id, NULL FROM compaction WHERE occurred_at BETWEEN $1 AND $2
         ),
         strand AS (
             SELECT DISTINCT session_id, thread_id, CASE WHEN is_main THEN coalesce(turn_id, 0) ELSE 0 END AS turn_id,
                             is_main
             FROM near JOIN thread ON thread.id = thread_id WHERE true {of_sessions}
         ),
         {filtered_messages},
         strand_turn AS (
             SELECT strand.*, turn.id, started_at
             FROM turn JOIN strand ON strand.thread_id = turn.thread_id
                                      AND strand.turn_id = CASE WHEN is_main THEN turn.id ELSE 0 END
         ),
         event AS (
             SELECT strand_turn.* EXCLUDE (id, started_at),
                    unnest([greatest(ended_at - duration_ms, started_at), ended_at]) AS moment,
                    unnest([true, false]) AS starts_duration
             FROM turn_span JOIN strand_turn ON strand_turn.id = turn_span.turn_id
             WHERE is_main AND (started_at IS NULL OR ended_at > started_at)
             UNION ALL BY NAME
             SELECT * EXCLUDE (id, started_at), started_at AS moment FROM strand_turn
             UNION ALL BY NAME
             {message_records}
             UNION ALL BY NAME
             SELECT strand.*, unnest([started_at, ended_at]) AS moment,
                    CASE WHEN has_exact_start AND outcome IN ('succeeded', 'failed') AND kind NOT IN ({waiting_kinds})
                         THEN ended_at END AS runs_until
             FROM {tool_call} JOIN tool ON tool.id = tool_id
             UNION ALL BY NAME
             SELECT strand.*, occurred_at AS moment
             FROM compaction JOIN strand USING (thread_id) WHERE NOT is_main
         )
         SELECT * EXCLUDE (is_main, is_first_record) FROM event WHERE moment IS NOT NULL
         ORDER BY thread_id, turn_id, moment, coalesce(is_first_record, false), message_id NULLS FIRST",
        of_sessions = selection.of_sessions(),
        filtered_messages = filtered_messages(selection),
        message_records = message_records(),
        tool_call = of_strand("tool_call"),
        waiting_kinds = waiting_kinds.join(", "),
    )
}
