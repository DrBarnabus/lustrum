use std::{collections::HashMap, ops::Range};

use duckdb::{Connection, params};
use lustrum_model::{ActivityHeatmap, Group, Timestamp, ToolKind};

use super::{calendar::Calendar, grouping::Grouping, selection::Selection};
use crate::QueryError;

/// Between two events further apart than this, a thread wasn't working, unless something is known to have been running.
const LONGEST_GAP_MS: i64 = 5 * 60_000;

fn waits_for_others(kind: ToolKind) -> bool {
    match kind {
        ToolKind::Question | ToolKind::Subagent => true,
        ToolKind::Shell | ToolKind::File | ToolKind::Search | ToolKind::Web | ToolKind::Mcp | ToolKind::Other => false,
    }
}

/// When each thread was working, in a temporary table, with the message that each stretch of work belongs to.
pub struct WorkTable<'a> {
    connection: &'a Connection,
    has_models: bool,
}

/// A stretch of time during which the same number of sessions was active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Level {
    pub starts_at: Timestamp,
    pub ends_at: Timestamp,
    pub sessions: u64,
}

impl<'a> WorkTable<'a> {
    /// Work that crosses either end of the range is cut off there.
    pub fn create(
        connection: &'a Connection,
        selection: &Selection,
        range: &Range<Timestamp>,
    ) -> Result<Self, QueryError> {
        let of_strand = |table: &str| {
            format!(
                "{table} JOIN strand ON strand.thread_id = {table}.thread_id
                 AND strand.turn_id = CASE WHEN is_main THEN coalesce({table}.turn_id, 0) ELSE 0 END"
            )
        };
        let waiting_kinds: Vec<_> = ToolKind::ALL
            .iter()
            .filter(|&&kind| waits_for_others(kind))
            .map(|kind| format!("'{}'", kind.name()))
            .collect();
        // A strand is a turn of a main thread, or all of a subagent. Each is read whole, however little of it is in the
        // range, because what fills a gap or owns some work can be any distance away.
        let query = format!(
            "CREATE TEMP TABLE work AS
             WITH near AS (
                 SELECT thread_id, turn_id FROM turn_span WHERE ended_at >= $1 AND ended_at - duration_ms <= $2
                 UNION ALL
                 SELECT thread_id, turn_id FROM message WHERE ended_at >= $1 AND occurred_at <= $2
                 UNION ALL
                 SELECT thread_id, turn_id FROM tool_call
                 WHERE coalesce(ended_at, started_at) >= $1 AND started_at <= $2
                 UNION ALL
                 SELECT thread_id, NULL FROM compaction WHERE occurred_at BETWEEN $1 AND $2
             ),
             strand AS (
                 SELECT DISTINCT thread_id, CASE WHEN is_main THEN coalesce(turn_id, 0) ELSE 0 END AS turn_id, is_main
                 FROM near JOIN thread ON thread.id = thread_id WHERE true {of_sessions}
             ),
             point AS (
                 SELECT strand.*, unnest([ended_at - duration_ms, ended_at]) AS moment, unnest([1, -1]) AS opened
                 FROM {turn_span} WHERE is_main
                 UNION ALL BY NAME
                 SELECT strand.*, started_at AS moment
                 FROM turn JOIN strand ON strand.thread_id = turn.thread_id
                                          AND strand.turn_id = CASE WHEN is_main THEN turn.id ELSE 0 END
                 UNION ALL BY NAME
                 SELECT strand.*, unnest([occurred_at, ended_at]) AS moment,
                        unnest([true, occurred_at = ended_at]) AS is_first_record,
                        message.id AS message_id, ended_at AS busy_until
                 FROM {message}
                 UNION ALL BY NAME
                 SELECT strand.*, unnest([started_at, ended_at]) AS moment,
                        CASE WHEN has_exact_start AND outcome IN ('succeeded', 'failed')
                                  AND kind NOT IN ({waiting_kinds})
                             THEN ended_at END AS busy_until
                 FROM {tool_call} JOIN tool ON tool.id = tool_id
                 UNION ALL BY NAME
                 SELECT strand.*, occurred_at AS moment
                 FROM compaction JOIN strand USING (thread_id) WHERE NOT is_main
             ),
             step AS (
                 SELECT thread_id, moment AS starts_at, lead(moment) OVER in_order AS ends_at,
                        sum(opened) OVER so_far > 0 AS is_recorded,
                        max(moment) FILTER (opened = -1) OVER strand AS recorded_until,
                        max(busy_until) OVER so_far AS busy_until,
                        coalesce(last_value(message_id IGNORE NULLS) OVER so_far,
                                 first_value(message_id IGNORE NULLS) OVER from_here) AS message_id
                 FROM point WHERE moment IS NOT NULL
                 WINDOW strand AS (PARTITION BY thread_id, turn_id),
                        in_order AS (strand ORDER BY moment, coalesce(is_first_record, false), message_id NULLS FIRST),
                        so_far AS (in_order ROWS UNBOUNDED PRECEDING),
                        from_here AS (in_order ROWS BETWEEN CURRENT ROW AND UNBOUNDED FOLLOWING)
             ),
             work AS (
                 SELECT thread.session_id, step.thread_id, message_id, location_id, source_id, skill_id,
                        greatest(starts_at, $3) AS starts_at, least(ends_at, $4) AS ends_at
                 FROM step JOIN thread ON thread.id = step.thread_id LEFT JOIN message ON message.id = message_id
                 WHERE starts_at < ends_at AND ends_at > $3 AND starts_at < $4
                       AND (is_recorded
                            OR ((recorded_until IS NULL OR starts_at > recorded_until)
                                AND (ends_at - starts_at <= $5 OR busy_until >= ends_at)))
             )
             SELECT * FROM work WHERE true {of_facts} {of_messages}",
            of_sessions = selection.of_sessions(),
            turn_span = of_strand("turn_span"),
            message = of_strand("message"),
            tool_call = of_strand("tool_call"),
            waiting_kinds = waiting_kinds.join(", "),
            of_facts = selection.of_facts(),
            of_messages = selection.of_messages(),
        );
        connection.execute(
            &query,
            params![
                range.start - LONGEST_GAP_MS,
                range.end + LONGEST_GAP_MS,
                range.start,
                range.end,
                LONGEST_GAP_MS
            ],
        )?;
        Ok(Self {
            connection,
            has_models: selection.has_models(),
        })
    }

    pub fn levels(&self) -> Result<Vec<Level>, QueryError> {
        let mut statement = self
            .connection
            .prepare("SELECT session_id, starts_at, ends_at FROM work ORDER BY ALL")?;
        let mut rows = statement.query([])?;
        let mut stretches: Vec<(i64, Range<Timestamp>)> = Vec::new();
        while let Some(row) = rows.next()? {
            let (session, work) = (row.get(0)?, row.get(1)?..row.get(2)?);
            match stretches.last_mut() {
                Some((last_session, stretch)) if *last_session == session && work.start <= stretch.end => {
                    stretch.end = stretch.end.max(work.end);
                }
                _ => stretches.push((session, work)),
            }
        }
        let mut changes: Vec<_> = stretches
            .into_iter()
            .flat_map(|(_, stretch)| [(stretch.start, true), (stretch.end, false)])
            .collect();
        changes.sort_unstable();
        Ok(levels(&changes))
    }

    /// Each group's active time, with overlaps within the group counted once.
    pub fn by_group(&self, grouping: Grouping) -> Result<HashMap<Group, u64>, QueryError> {
        let (columns, key, joins) = (grouping.columns(), grouping.key(), grouping.joins());
        let fact = match (grouping, self.has_models) {
            (Grouping::Model, false) => "(SELECT work.*, model_id FROM work JOIN model_call USING (message_id))",
            (Grouping::Model, true) => {
                "(SELECT work.*, model_id FROM work JOIN model_call USING (message_id)
                  WHERE coalesce(model_id, 0) IN (SELECT id FROM chosen_model))"
            }
            _ => "work",
        };
        let query = format!(
            "SELECT * EXCLUDE active_ms, sum(active_ms) FROM (
                 SELECT {columns}, greatest(0, ends_at - greatest(starts_at, coalesce(
                            max(ends_at) OVER (PARTITION BY {key} ORDER BY starts_at
                                               ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING),
                            starts_at))) AS active_ms
                 FROM {fact} AS fact {joins}
             ) GROUP BY ALL"
        );
        let mut statement = self.connection.prepare(&query)?;
        let rows = statement.query_map([], |row| Ok((grouping.group(row)?, row.get(grouping.column_count())?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

fn levels(changes: &[(Timestamp, bool)]) -> Vec<Level> {
    let mut sessions = 0_u64;
    let mut levels = Vec::new();
    for pair in changes.windows(2) {
        let &[(starts_at, is_start), (ends_at, _)] = pair else {
            continue;
        };
        sessions = if is_start { sessions + 1 } else { sessions - 1 };
        if sessions > 0 && starts_at < ends_at {
            levels.push(Level {
                starts_at,
                ends_at,
                sessions,
            });
        }
    }
    levels
}

fn length(range: Range<Timestamp>) -> u64 {
    u64::try_from(range.end - range.start).unwrap_or(0)
}

pub fn active_ms(levels: &[Level], range: &Range<Timestamp>) -> u64 {
    levels
        .iter()
        .map(|level| length(level.starts_at.max(range.start)..level.ends_at.min(range.end)))
        .sum()
}

fn split(levels: &[Level], starts: &[Timestamp], mut visit: impl FnMut(usize, Level)) {
    for level in levels {
        let first = starts
            .partition_point(|&start| start <= level.starts_at)
            .saturating_sub(1);
        for (bucket, &start) in starts.iter().enumerate().skip(first) {
            if start >= level.ends_at {
                break;
            }
            let next = starts.get(bucket + 1).copied().unwrap_or(Timestamp::MAX);
            let part = Level {
                starts_at: level.starts_at.max(start),
                ends_at: level.ends_at.min(next),
                sessions: level.sessions,
            };
            if part.starts_at < part.ends_at {
                visit(bucket, part);
            }
        }
    }
}

pub fn active_ms_by_bucket(levels: &[Level], starts: &[Timestamp]) -> Vec<u64> {
    let mut active_ms = vec![0; starts.len()];
    split(levels, starts, |bucket, part| {
        if let Some(active_ms) = active_ms.get_mut(bucket) {
            *active_ms += length(part.starts_at..part.ends_at);
        }
    });
    active_ms
}

pub fn peaks(levels: &[Level], starts: &[Timestamp]) -> Vec<u64> {
    let mut peaks = vec![0; starts.len()];
    split(levels, starts, |bucket, part| {
        if let Some(peak) = peaks.get_mut(bucket) {
            *peak = part.sessions.max(*peak);
        }
    });
    peaks
}

pub fn heatmap(levels: &[Level], range: &Range<Timestamp>, calendar: &Calendar) -> Result<ActivityHeatmap, QueryError> {
    let mut heatmap = ActivityHeatmap::default();
    for level in levels {
        let mut at = level.starts_at.max(range.start);
        while at < level.ends_at {
            let hour = calendar.local_hour(at)?;
            let until = hour.ends_at.min(level.ends_at);
            let day = heatmap.active_ms.get_mut(hour.weekday);
            if let Some(active_ms) = day.and_then(|day| day.get_mut(hour.hour)) {
                *active_ms += length(at..until);
            }
            at = until;
        }
    }
    Ok(heatmap)
}
