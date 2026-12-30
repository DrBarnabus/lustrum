use std::{collections::HashMap, ops::Range};

use duckdb::{Connection, OptionalExt, Row, params, types::FromSqlError};
use lustrum_model::{
    BucketSize, DescriptorRow, Period, ResultSizes, SelectedTool, SessionKey, SlowCall, ThreadId, Timestamp, Tool,
    ToolBucket, ToolDetail, ToolKind, ToolReport, ToolRow, ToolSeries, ToolTime, ToolTotals, Tools, ToolsRequest,
};

use super::{bucket_size, calendar::Calendar, grouping::id_list, recorded, resolve, selection::Selection};
use crate::{
    QueryError,
    rows::{self, rows},
};

/// A tool can have one for each file that it ever touched.
pub const MOST_DESCRIPTORS: usize = 100;
pub const MOST_SLOW_CALLS: usize = 20;

/// What [`totals`] reads, of the rows of [`calls`].
const TOTALS: &str = "count(*) AS calls,
    count(*) FILTER (WHERE outcome = 'succeeded'),
    count(*) FILTER (WHERE outcome = 'failed'),
    count(*) FILTER (WHERE outcome = 'denied'),
    sum(elapsed_ms), quantile_disc(elapsed_ms, 0.5), quantile_disc(elapsed_ms, 0.95),
    count(elapsed_ms) FILTER (WHERE has_exact_start),
    quantile_disc(elapsed_ms, 0.5) FILTER (WHERE has_exact_start),
    quantile_disc(elapsed_ms, 0.95) FILTER (WHERE has_exact_start),
    sum(result_bytes) FILTER (WHERE has_run), max(result_bytes) FILTER (WHERE has_run)";

rows! {
    struct SessionCalls {
        session_id: i64,
        calls: u64,
        failed: u64,
    }

    struct BucketOutcomes {
        bucket_starts_at: i64,
        succeeded: u64,
        failed: u64,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CallCounts {
    pub calls: u64,
    pub failed: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Outcomes {
    pub succeeded: u64,
    pub failed: u64,
}

/// What the model calls of [`calls`] are looked for in. No earlier one can belong to them.
const MODEL_CALLS: &str = "(SELECT * FROM model_call WHERE occurred_at >= (
    SELECT min(occurred_at) FROM message
    WHERE id IN (SELECT message_id FROM tool_call WHERE started_at >= $1 AND started_at < $2)))";

/// The calls that started from $1 until $2 and pass the filter.
fn calls(selection: &Selection) -> String {
    calls_with(selection, "")
}

/// Those of [`calls`] that also meet a condition, which starts with `AND`.
fn calls_with(selection: &Selection, condition: &str) -> String {
    let calls = format!(
        "SELECT *, outcome IN ('succeeded', 'failed') AS has_run,
                CASE WHEN has_run THEN greatest(ended_at - started_at, 0) END AS elapsed_ms
         FROM tool_call WHERE started_at >= $1 AND started_at < $2 {condition} {} {}",
        selection.of_facts(),
        selection.of_messages(MODEL_CALLS),
    );
    selection.in_hours(&calls, "started_at") + " AS call"
}

pub fn tools(connection: &Connection, request: &ToolsRequest) -> Result<Tools, QueryError> {
    let filter = &request.filter;
    let calendar = Calendar::new(&filter.time_zone)?;
    let Some(period) = resolve(filter.dates, recorded(connection, &calendar)?)? else {
        return Ok(Tools {
            report: nothing_called(),
            selected: request.selected.as_ref().map(|_| ToolDetail {
                totals: ToolTotals::ZERO,
                descriptors: 0,
                by_descriptor: Vec::new(),
                over_time: ToolSeries {
                    bucket_size: BucketSize::Day,
                    buckets: Vec::new(),
                },
                slowest: Vec::new(),
            }),
        });
    };
    let range = calendar.range(period)?;
    let selection = Selection::create(connection, filter, &calendar, &range)?;
    let selected = match &request.selected {
        Some(selected) => Some(detail(connection, &selection, &calendar, period, selected)?),
        None => None,
    };
    Ok(Tools {
        report: report(connection, &selection, period, &range)?,
        selected,
    })
}

pub fn nothing_called() -> ToolReport {
    ToolReport {
        period: None,
        total: ToolTotals::ZERO,
        rows: Vec::new(),
    }
}

pub fn report(
    connection: &Connection,
    selection: &Selection,
    period: Period,
    range: &Range<Timestamp>,
) -> Result<ToolReport, QueryError> {
    let query = format!(
        "SELECT grouping(tool.id) = 1 AS is_total, any_value(name), any_value(kind), any_value(mcp_server), {TOTALS}
         FROM {} JOIN tool ON tool.id = tool_id
         GROUP BY GROUPING SETS ((), (tool.id))
         ORDER BY calls DESC, any_value(name)",
        calls(selection)
    );
    let mut statement = connection.prepare(&query)?;
    let mut total = ToolTotals::ZERO;
    let mut tools = Vec::new();
    let mut rows = statement.query([range.start, range.end])?;
    while let Some(row) = rows.next()? {
        let totals = totals(row, 4)?;
        if row.get(0)? {
            total = totals;
        } else {
            tools.push(ToolRow {
                tool: Tool {
                    name: row.get(1)?,
                    kind: kind(row, 2)?,
                    mcp_server: row.get(3)?,
                },
                totals,
            });
        }
    }
    Ok(ToolReport {
        period: Some(period),
        total,
        rows: tools,
    })
}

fn kind(row: &Row<'_>, column: usize) -> duckdb::Result<ToolKind> {
    let name: String = row.get(column)?;
    ToolKind::from_name(&name).ok_or(FromSqlError::InvalidType.into())
}

/// Reads `TOTALS`, of which `first` is the index of the first column.
fn totals(row: &Row<'_>, first: usize) -> duckdb::Result<ToolTotals> {
    let time = match row.get(first + 4)? {
        Some(total_ms) => Some(ToolTime {
            total_ms,
            p50_ms: row.get(first + 5)?,
            p95_ms: row.get(first + 6)?,
            exactly_timed_calls: row.get(first + 7)?,
            exact_p50_ms: row.get(first + 8)?,
            exact_p95_ms: row.get(first + 9)?,
        }),
        None => None,
    };
    let results = match row.get(first + 10)? {
        Some(total_bytes) => Some(ResultSizes {
            total_bytes,
            largest_bytes: row.get(first + 11)?,
        }),
        None => None,
    };
    Ok(ToolTotals {
        calls: row.get(first)?,
        succeeded: row.get(first + 1)?,
        failed: row.get(first + 2)?,
        denied: row.get(first + 3)?,
        time,
        results,
    })
}

/// Conditions for [`calls_with`], by ID so that DuckDB can use them while it reads the calls.
struct Chosen {
    kind: ToolKind,
    of_tool: String,
    /// The same as `of_tool` if no descriptor was selected.
    of_selected: String,
}

impl Chosen {
    /// `None` if there is no such tool.
    fn find(connection: &Connection, selected: &SelectedTool) -> Result<Option<Self>, QueryError> {
        let tool = connection
            .query_row("SELECT id, kind FROM tool WHERE name = ?", [&selected.name], |row| {
                Ok((row.get::<_, i64>(0)?, kind(row, 1)?))
            })
            .optional()?;
        let Some((id, kind)) = tool else {
            return Ok(None);
        };
        let of_tool = format!("AND tool_id = {id}");
        let of_selected = match &selected.descriptor {
            None => of_tool.clone(),
            Some(value) => {
                let query = "SELECT id FROM descriptor WHERE value = ?";
                let id: Option<i64> = connection.query_row(query, [value], |row| row.get(0)).optional()?;
                id.map_or_else(
                    || "AND false".to_owned(),
                    |id| format!("{of_tool} AND descriptor_id = {id}"),
                )
            }
        };
        Ok(Some(Self {
            kind,
            of_tool,
            of_selected,
        }))
    }
}

fn detail(
    connection: &Connection,
    selection: &Selection,
    calendar: &Calendar,
    period: Period,
    selected: &SelectedTool,
) -> Result<ToolDetail, QueryError> {
    let range = calendar.range(period)?;
    let bucket_size = bucket_size(period);
    let starts = calendar.buckets(period, bucket_size)?;
    let Some(chosen) = Chosen::find(connection, selected)? else {
        return Ok(ToolDetail {
            totals: ToolTotals::ZERO,
            descriptors: 0,
            by_descriptor: Vec::new(),
            over_time: ToolSeries {
                bucket_size,
                buckets: filled(&starts, &HashMap::new()),
            },
            slowest: Vec::new(),
        });
    };
    let (descriptors, by_descriptor) = by_descriptor(connection, &calls_with(selection, &chosen.of_tool), &range)?;
    let calls = calls_with(selection, &chosen.of_selected);
    let (totals, buckets) = over_time(connection, &calls, &range, &starts)?;
    Ok(ToolDetail {
        totals,
        descriptors,
        by_descriptor,
        over_time: ToolSeries { bucket_size, buckets },
        slowest: if chosen.kind.waits_for_a_person() {
            Vec::new()
        } else {
            slowest(connection, &calls, &range)?
        },
    })
}

/// How many descriptors there are, and the most called ones.
fn by_descriptor(
    connection: &Connection,
    calls: &str,
    range: &Range<Timestamp>,
) -> Result<(u64, Vec<DescriptorRow>), QueryError> {
    let query = format!(
        "SELECT count(*) OVER () AS descriptors, any_value(value), {TOTALS}
         FROM {calls} LEFT JOIN descriptor ON descriptor.id = descriptor_id
         GROUP BY descriptor_id
         ORDER BY calls DESC, any_value(value) NULLS LAST
         LIMIT {MOST_DESCRIPTORS}"
    );
    let mut statement = connection.prepare(&query)?;
    let mut descriptors = 0;
    let mut most_called = Vec::new();
    let mut rows = statement.query([range.start, range.end])?;
    while let Some(row) = rows.next()? {
        descriptors = row.get(0)?;
        most_called.push(DescriptorRow {
            descriptor: row.get(1)?,
            totals: totals(row, 2)?,
        });
    }
    Ok((descriptors, most_called))
}

/// The totals of all calls, and those of each bucket.
fn over_time(
    connection: &Connection,
    calls: &str,
    range: &Range<Timestamp>,
    starts: &[Timestamp],
) -> Result<(ToolTotals, Vec<ToolBucket>), QueryError> {
    let query = format!(
        "SELECT bucket_starts_at, {TOTALS}
         FROM {calls} ASOF JOIN (SELECT unnest($3::BIGINT[]) AS bucket_starts_at) ON started_at >= bucket_starts_at
         GROUP BY GROUPING SETS ((), (bucket_starts_at))"
    );
    let mut statement = connection.prepare(&query)?;
    let mut total = ToolTotals::ZERO;
    let mut called = HashMap::new();
    let buckets = id_list(starts.iter().copied().map(Some));
    let mut rows = statement.query(params![range.start, range.end, buckets])?;
    while let Some(row) = rows.next()? {
        let totals = totals(row, 1)?;
        match row.get(0)? {
            Some(starts_at) => {
                called.insert(starts_at, totals);
            }
            None => total = totals,
        }
    }
    Ok((total, filled(starts, &called)))
}

fn filled(starts: &[Timestamp], called: &HashMap<Timestamp, ToolTotals>) -> Vec<ToolBucket> {
    let bucket = |&starts_at| ToolBucket {
        starts_at,
        totals: called.get(&starts_at).copied().unwrap_or(ToolTotals::ZERO),
    };
    starts.iter().map(bucket).collect()
}

fn slowest(connection: &Connection, calls: &str, range: &Range<Timestamp>) -> Result<Vec<SlowCall>, QueryError> {
    let query = format!(
        "SELECT agent_type, session.external_id, thread.external_id, slow.external_id, value, started_at, elapsed_ms,
                has_exact_start
         FROM (
             SELECT * FROM {calls} WHERE elapsed_ms IS NOT NULL
             ORDER BY elapsed_ms DESC, started_at DESC, id LIMIT {MOST_SLOW_CALLS}
         ) AS slow
         JOIN session ON session.id = slow.session_id
         JOIN thread ON thread.id = slow.thread_id
         LEFT JOIN descriptor ON descriptor.id = descriptor_id
         ORDER BY elapsed_ms DESC, started_at DESC, slow.id"
    );
    let mut statement = connection.prepare(&query)?;
    let slowest = statement.query_map([range.start, range.end], |row| {
        let thread: String = row.get(2)?;
        Ok(SlowCall {
            session: SessionKey {
                agent_type: row.get(0)?,
                id: row.get(1)?,
            },
            thread: if thread.is_empty() {
                ThreadId::Main
            } else {
                ThreadId::Subagent(thread)
            },
            id: row.get(3)?,
            descriptor: row.get(4)?,
            started_at: row.get(5)?,
            elapsed_ms: row.get(6)?,
            has_exact_start: row.get(7)?,
        })
    })?;
    Ok(slowest.collect::<Result<_, _>>()?)
}

/// The calls of each session that has any.
pub fn by_session(
    connection: &Connection,
    selection: &Selection,
    range: &Range<Timestamp>,
) -> Result<HashMap<i64, CallCounts>, QueryError> {
    let query = format!(
        "SELECT session_id, count(*)::UBIGINT AS calls,
                (count(*) FILTER (WHERE outcome = 'failed'))::UBIGINT AS failed
         FROM {} GROUP BY session_id",
        calls(selection)
    );
    let mut by_session = HashMap::new();
    rows::read(
        &mut connection.prepare(&query)?,
        [range.start, range.end],
        |row: SessionCalls| {
            let SessionCalls {
                session_id,
                calls,
                failed,
            } = row;
            by_session.insert(session_id, CallCounts { calls, failed });
        },
    )?;
    Ok(by_session)
}

/// What became of the calls that started in each bucket that has any.
pub fn outcomes(
    connection: &Connection,
    selection: &Selection,
    range: &Range<Timestamp>,
    starts: &[Timestamp],
) -> Result<HashMap<Timestamp, Outcomes>, QueryError> {
    let query = format!(
        "SELECT bucket_starts_at, (count(*) FILTER (WHERE outcome = 'succeeded'))::UBIGINT AS succeeded,
                (count(*) FILTER (WHERE outcome = 'failed'))::UBIGINT AS failed
         FROM {} ASOF JOIN (SELECT unnest($3::BIGINT[]) AS bucket_starts_at) ON started_at >= bucket_starts_at
         GROUP BY bucket_starts_at",
        calls(selection)
    );
    let mut outcomes = HashMap::new();
    let buckets = id_list(starts.iter().copied().map(Some));
    rows::read(
        &mut connection.prepare(&query)?,
        params![range.start, range.end, buckets],
        |row: BucketOutcomes| {
            let BucketOutcomes {
                bucket_starts_at,
                succeeded,
                failed,
            } = row;
            outcomes.insert(bucket_starts_at, Outcomes { succeeded, failed });
        },
    )?;
    Ok(outcomes)
}
