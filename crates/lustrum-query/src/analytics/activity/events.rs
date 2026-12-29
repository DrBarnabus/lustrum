use std::ops::Range;

use duckdb::{Connection, params};
use lustrum_model::{
    Outcome, Timestamp, ToolKind,
    activity::{self, LONGEST_GAP_MS, Stretch},
};

use super::Message;
use crate::{
    QueryError,
    analytics::selection::Selection,
    rows::{self, rows},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Strand {
    pub session_id: i64,
    pub thread_id: i64,
    /// 0 for a subagent, and for what a main thread does outside its turns.
    turn_id: i64,
}

rows! {
    /// A turn, unless one of the fields that only something else has is set.
    struct Fact {
        session_id: i64,
        thread_id: i64,
        strand_turn_id: i64,
        starts_at: Option<i64>,
        ends_at: Option<i64>,
        duration_ms: Option<i64>,
        is_compaction: Option<bool>,
        has_run_throughout: Option<bool>,
        message_id: Option<i64>,
        location_id: Option<i64>,
        skill_id: Option<i64>,
        passes_filter: Option<bool>,
    }
}

impl Fact {
    fn strand(&self) -> Strand {
        Strand {
            session_id: self.session_id,
            thread_id: self.thread_id,
            turn_id: self.strand_turn_id,
        }
    }

    fn add_to(&self, strand: &mut activity::Strand<Message>) {
        if let (Some(ended_at), Some(duration_ms)) = (self.ends_at, self.duration_ms) {
            return strand.add_duration(ended_at, duration_ms);
        }
        let Some(starts_at) = self.starts_at else {
            return;
        };
        if let Some(id) = self.message_id {
            let message = Message {
                id,
                location_id: self.location_id,
                skill_id: self.skill_id,
                passes_filter: self.passes_filter.unwrap_or(false),
            };
            strand.add_message(message, starts_at, self.ends_at.unwrap_or(starts_at));
        } else if let Some(has_run_throughout) = self.has_run_throughout {
            strand.add_tool_call(starts_at, self.ends_at, has_run_throughout);
        } else if self.is_compaction.is_some() {
            strand.add_compaction(starts_at);
        } else {
            strand.add_turn(starts_at);
        }
    }
}

/// Visits when every strand was working that could have been in the range. Each is read whole, however little of it is in
/// the range, because what fills a gap or owns some work can be any distance away.
pub fn read_strands(
    connection: &Connection,
    selection: &Selection,
    range: &Range<Timestamp>,
    mut visit: impl FnMut(Strand, Vec<Stretch<Message>>),
) -> Result<(), QueryError> {
    let mut statement = connection.prepare(&query(selection))?;
    let near = params![range.start - LONGEST_GAP_MS, range.end + LONGEST_GAP_MS];
    let mut current = None;
    let mut facts = activity::Strand::default();
    rows::read(&mut statement, near, |fact: Fact| {
        let strand = fact.strand();
        if current != Some(strand)
            && let Some(finished) = current.replace(strand)
        {
            visit(finished, facts.finish());
        }
        fact.add_to(&mut facts);
    })?;
    if let Some(last) = current {
        visit(last, facts.finish());
    }
    Ok(())
}

pub fn of_strand(table: &str) -> String {
    format!(
        "{table} JOIN strand ON strand.thread_id = {table}.thread_id
         AND strand_turn_id = CASE WHEN is_main THEN coalesce({table}.turn_id, 0) ELSE 0 END"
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

fn names<T: Copy>(all: &[T], is_named: fn(T) -> bool, name: fn(T) -> &'static str) -> String {
    let named = all.iter().filter(|value| is_named(**value));
    named
        .map(|value| format!("'{}'", name(*value)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn query(selection: &Selection) -> String {
    // The last condition on tool calls is `lustrum_model::activity::has_run_throughout`.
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
             SELECT DISTINCT session_id, thread_id, is_main,
                             CASE WHEN is_main THEN coalesce(turn_id, 0) ELSE 0 END AS strand_turn_id
             FROM near JOIN thread ON thread.id = thread_id WHERE true {of_sessions} {of_threads}
         ),
         {filtered_messages},
         fact AS (
             SELECT strand.*, started_at AS starts_at
             FROM turn JOIN strand ON strand.thread_id = turn.thread_id
                                      AND strand_turn_id = CASE WHEN is_main THEN turn.id ELSE 0 END
             UNION ALL BY NAME
             SELECT strand.*, ended_at AS ends_at, duration_ms FROM {turn_span} WHERE is_main
             UNION ALL BY NAME
             SELECT strand.*, occurred_at AS starts_at, ended_at AS ends_at, message_id, location_id, skill_id,
                    passes_filter
             FROM {message}
             UNION ALL BY NAME
             SELECT strand.*, started_at AS starts_at, ended_at AS ends_at,
                    coalesce(has_exact_start AND outcome IN ({ran}) AND kind NOT IN ({waiting}), false)
                        AS has_run_throughout
             FROM {tool_call} JOIN tool ON tool.id = tool_id
             UNION ALL BY NAME
             SELECT strand.*, occurred_at AS starts_at, true AS is_compaction
             FROM compaction JOIN strand USING (thread_id) WHERE NOT is_main
         )
         SELECT * EXCLUDE (is_main) FROM fact ORDER BY thread_id, strand_turn_id",
        of_sessions = selection.of_sessions(),
        of_threads = selection.of_threads(),
        filtered_messages = filtered_messages(selection),
        turn_span = of_strand("turn_span"),
        message = of_strand("filtered"),
        tool_call = of_strand("tool_call"),
        ran = names(Outcome::ALL, Outcome::has_run, Outcome::name),
        waiting = names(ToolKind::ALL, ToolKind::waits_for_others, ToolKind::name),
    )
}
