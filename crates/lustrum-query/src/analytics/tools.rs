use std::{
    collections::{BTreeMap, HashMap, btree_map::Entry},
    ops::Range,
};

use duckdb::{Connection, OptionalExt, Row, params, types::FromSqlError};
use lustrum_model::{
    BucketSize, CallList, DescriptorChoice, DescriptorOrder, DescriptorRow, FirstOf, ListedCall, NamedSession,
    NamedSubagent, Outcome, Period, Project, ResultSizes, SessionKey, ThreadId, Timestamp, Tool, ToolBucket,
    ToolDetail, ToolKind, ToolReport, ToolRequest, ToolRow, ToolSeries, ToolTime, ToolTotals,
};

use super::{
    bucket_size,
    calendar::Calendar,
    grouping::{Grouping, id_list, project},
    recorded, resolve,
    selection::Selection,
};
use crate::{
    QueryError,
    rows::{self, rows},
};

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

pub fn tool(connection: &Connection, request: &ToolRequest) -> Result<ToolDetail, QueryError> {
    let filter = &request.filter;
    let calendar = Calendar::new(&filter.time_zone)?;
    let Some(period) = resolve(filter.dates, recorded(connection, &calendar)?)? else {
        return Ok(not_called(None, BucketSize::Day, &[]));
    };
    let range = calendar.range(period)?;
    let selection = Selection::create(connection, filter, &calendar, &range)?;
    let bucket_size = bucket_size(period);
    let starts = calendar.buckets(period, bucket_size)?;
    let Some(chosen) = Chosen::find(connection, request)? else {
        return Ok(not_called(Some(period), bucket_size, &starts));
    };
    let of_tool = calls_with(&selection, &chosen.of_tool);
    let descriptors = by_descriptor(connection, &of_tool, request.descriptors_by, &range)?;
    let of_descriptor = calls_with(&selection, &chosen.of_descriptor);
    let (totals, buckets) = over_time(connection, &of_descriptor, &range, &starts)?;
    let (calls, sessions) = listed(connection, &of_descriptor, request.calls, &totals, &range)?;
    Ok(ToolDetail {
        period: Some(period),
        totals,
        over_time: ToolSeries { bucket_size, buckets },
        descriptors,
        calls,
        sessions,
    })
}

fn not_called(period: Option<Period>, bucket_size: BucketSize, starts: &[Timestamp]) -> ToolDetail {
    ToolDetail {
        period,
        totals: ToolTotals::ZERO,
        over_time: ToolSeries {
            bucket_size,
            buckets: filled(starts, &HashMap::new()),
        },
        descriptors: none(),
        calls: none(),
        sessions: Vec::new(),
    }
}

fn none<T>() -> FirstOf<T> {
    FirstOf {
        total: 0,
        first: Vec::new(),
    }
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
    of_tool: String,
    /// The same as `of_tool` if any descriptor will do.
    of_descriptor: String,
}

impl Chosen {
    /// `None` if there is no such tool.
    fn find(connection: &Connection, request: &ToolRequest) -> Result<Option<Self>, QueryError> {
        let query = "SELECT id FROM tool WHERE name = ?";
        let id: Option<i64> = connection
            .query_row(query, [&request.name], |row| row.get(0))
            .optional()?;
        let Some(id) = id else {
            return Ok(None);
        };
        let of_tool = format!("AND tool_id = {id}");
        let of_descriptor = match &request.descriptor {
            DescriptorChoice::Any => of_tool.clone(),
            DescriptorChoice::Without => format!("{of_tool} AND descriptor_id IS NULL"),
            DescriptorChoice::Only(value) => {
                let query = "SELECT id FROM descriptor WHERE value = ?";
                let id: Option<i64> = connection.query_row(query, [value], |row| row.get(0)).optional()?;
                id.map_or_else(
                    || "AND false".to_owned(),
                    |id| format!("{of_tool} AND descriptor_id = {id}"),
                )
            }
        };
        Ok(Some(Self { of_tool, of_descriptor }))
    }
}

fn by_descriptor(
    connection: &Connection,
    calls: &str,
    order: DescriptorOrder,
    range: &Range<Timestamp>,
) -> Result<FirstOf<DescriptorRow>, QueryError> {
    let value = match order {
        DescriptorOrder::Calls => "calls",
        DescriptorOrder::FailureRate => {
            "count(*) FILTER (WHERE outcome = 'failed') / nullif(count(*) FILTER (WHERE has_run), 0)"
        }
        DescriptorOrder::P50 => "quantile_disc(elapsed_ms, 0.5)",
        DescriptorOrder::P95 => "quantile_disc(elapsed_ms, 0.95)",
        DescriptorOrder::TotalTime => "sum(elapsed_ms)",
    };
    let query = format!(
        "SELECT count(*) OVER () AS descriptors, any_value(value), {TOTALS}
         FROM {calls} LEFT JOIN descriptor ON descriptor.id = descriptor_id
         GROUP BY descriptor_id
         ORDER BY {value} DESC NULLS LAST, calls DESC, any_value(value) NULLS LAST
         LIMIT {}",
        FirstOf::<DescriptorRow>::MOST
    );
    let mut statement = connection.prepare(&query)?;
    let mut descriptors = none();
    let mut rows = statement.query([range.start, range.end])?;
    while let Some(row) = rows.next()? {
        descriptors.total = row.get(0)?;
        descriptors.first.push(DescriptorRow {
            descriptor: row.get(1)?,
            totals: totals(row, 2)?,
        });
    }
    Ok(descriptors)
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

/// The first calls of a list, and their sessions. `totals` are those of `calls`.
fn listed(
    connection: &Connection,
    calls: &str,
    list: CallList,
    totals: &ToolTotals,
    range: &Range<Timestamp>,
) -> Result<(FirstOf<ListedCall>, Vec<NamedSession>), QueryError> {
    let (condition, order) = match list {
        CallList::Slowest => ("elapsed_ms IS NOT NULL", "elapsed_ms DESC, started_at DESC"),
        CallList::Failed => ("outcome = 'failed'", "started_at DESC"),
        CallList::Denied => ("outcome = 'denied'", "started_at DESC"),
        CallList::LargestResults => (
            "has_run AND result_bytes IS NOT NULL",
            "result_bytes DESC, started_at DESC",
        ),
    };
    let total = match list {
        CallList::Slowest => totals.succeeded + totals.failed,
        CallList::Failed => totals.failed,
        CallList::Denied => totals.denied,
        CallList::LargestResults => {
            let query = format!("SELECT count(*) FROM {calls} WHERE {condition}");
            connection.query_row(&query, [range.start, range.end], |row| row.get(0))?
        }
    };
    let query = format!(
        "SELECT {}, agent_type, session.external_id, title, subagent_type, thread.external_id, listed.external_id,
                value, started_at, outcome, elapsed_ms, has_exact_start,
                CASE WHEN has_run THEN result_bytes END
         FROM (SELECT * FROM {calls} WHERE {condition} ORDER BY {order}, external_id LIMIT {}) AS listed
         JOIN session ON session.id = listed.session_id
         JOIN thread ON thread.id = listed.thread_id
         LEFT JOIN project ON project.id = session.project_id
         LEFT JOIN descriptor ON descriptor.id = descriptor_id
         ORDER BY {order}, listed.external_id",
        Grouping::Project.columns(),
        FirstOf::<ListedCall>::MOST
    );
    let first_column = Grouping::Project.column_count();
    let mut statement = connection.prepare(&query)?;
    let mut rows = statement.query([range.start, range.end])?;
    let mut listed = Vec::new();
    let mut sessions: BTreeMap<SessionKey, Description> = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let session = SessionKey {
            agent_type: row.get(first_column)?,
            id: row.get(first_column + 1)?,
        };
        let description = match sessions.entry(session.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(Description {
                title: row.get(first_column + 2)?,
                project: project(row)?,
                subagents: BTreeMap::new(),
            }),
        };
        let thread: String = row.get(first_column + 4)?;
        let thread = if thread.is_empty() {
            ThreadId::Main
        } else {
            description.subagents.insert(thread.clone(), row.get(first_column + 3)?);
            ThreadId::Subagent(thread)
        };
        listed.push(ListedCall {
            session,
            thread,
            id: row.get(first_column + 5)?,
            descriptor: row.get(first_column + 6)?,
            started_at: row.get(first_column + 7)?,
            outcome: outcome(row, first_column + 8)?,
            elapsed_ms: row.get(first_column + 9)?,
            has_exact_start: row.get(first_column + 10)?,
            result_bytes: row.get(first_column + 11)?,
        });
    }
    let sessions = sessions.into_iter().map(named).collect();
    Ok((FirstOf { total, first: listed }, sessions))
}

struct Description {
    title: Option<String>,
    project: Option<Project>,
    /// The type of each, by its ID.
    subagents: BTreeMap<String, Option<String>>,
}

fn named((session, description): (SessionKey, Description)) -> NamedSession {
    let Description {
        title,
        project,
        subagents,
    } = description;
    let subagent = |(id, subagent_type)| NamedSubagent { id, subagent_type };
    NamedSession {
        session,
        title,
        project,
        subagents: subagents.into_iter().map(subagent).collect(),
    }
}

fn outcome(row: &Row<'_>, column: usize) -> duckdb::Result<Outcome> {
    let name: String = row.get(column)?;
    Outcome::from_name(&name).ok_or(FromSqlError::InvalidType.into())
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
