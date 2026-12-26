use std::{collections::HashMap, ops::Range};

use duckdb::{Connection, Row, types::FromSqlError};
use lustrum_model::{ResultSizes, Timestamp, Tool, ToolKind, ToolRow, ToolTime, ToolTotals};

use super::selection::Selection;
use crate::{
    QueryError,
    rows::{self, rows},
};

rows! {
    struct SessionCalls {
        session_id: i64,
        calls: u64,
        failed: u64,
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CallCounts {
    pub calls: u64,
    pub failed: u64,
}

/// The calls that started from $1 until $2 and pass the filter.
fn calls(selection: &Selection) -> String {
    format!(
        "(SELECT *, outcome IN ('succeeded', 'failed') AS has_run,
                 CASE WHEN has_run THEN greatest(ended_at - started_at, 0) END AS elapsed_ms
          FROM tool_call WHERE started_at >= $1 AND started_at < $2 {} {}) AS call",
        selection.of_facts(),
        selection.of_messages("model_call"),
    )
}

pub fn tool_totals(
    connection: &Connection,
    selection: &Selection,
    range: &Range<Timestamp>,
) -> Result<(ToolTotals, Vec<ToolRow>), QueryError> {
    let query = format!(
        "SELECT grouping(tool.id) = 1 AS is_total, any_value(name), any_value(kind), any_value(mcp_server),
                count(*) AS calls,
                count(*) FILTER (WHERE outcome = 'succeeded'),
                count(*) FILTER (WHERE outcome = 'failed'),
                count(*) FILTER (WHERE outcome = 'denied'),
                sum(elapsed_ms), quantile_disc(elapsed_ms, 0.5), quantile_disc(elapsed_ms, 0.95),
                count(elapsed_ms) FILTER (WHERE has_exact_start),
                sum(result_bytes) FILTER (WHERE has_run), max(result_bytes) FILTER (WHERE has_run)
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
        if row.get(0)? {
            total = totals(row)?;
        } else {
            let kind: String = row.get(2)?;
            tools.push(ToolRow {
                tool: Tool {
                    name: row.get(1)?,
                    kind: ToolKind::from_name(&kind).ok_or(duckdb::Error::from(FromSqlError::InvalidType))?,
                    mcp_server: row.get(3)?,
                },
                totals: totals(row)?,
            });
        }
    }
    Ok((total, tools))
}

fn totals(row: &Row<'_>) -> duckdb::Result<ToolTotals> {
    let time = match row.get(8)? {
        Some(total_ms) => Some(ToolTime {
            total_ms,
            p50_ms: row.get(9)?,
            p95_ms: row.get(10)?,
            exactly_timed_calls: row.get(11)?,
        }),
        None => None,
    };
    let results = match row.get(12)? {
        Some(total_bytes) => Some(ResultSizes {
            total_bytes,
            largest_bytes: row.get(13)?,
        }),
        None => None,
    };
    Ok(ToolTotals {
        calls: row.get(4)?,
        succeeded: row.get(5)?,
        failed: row.get(6)?,
        denied: row.get(7)?,
        time,
        results,
    })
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
