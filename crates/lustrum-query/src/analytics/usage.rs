use std::{collections::HashMap, ops::Range};

use duckdb::{Connection, Row, params};
use lustrum_model::{Cost, Group, Timestamp, Tokens, Totals, Usage};

use super::{grouping::Grouping, selection::Selection};
use crate::QueryError;

/// The bucket of everything before the period. Those of the period count from 1.
const PREVIOUS: i64 = 0;

const IN_EITHER_PERIOD: &str = "occurred_at >= $1 AND occurred_at < $4 AND (occurred_at < $2 OR occurred_at >= $3)";

const TOTALS: &str = "sum(priced_calls), sum(cost_nanodollars), sum(unpriced_tokens), sum(input_tokens),
    sum(output_tokens), sum(thinking_tokens), sum(cache_read_tokens), sum(cache_write_5m_tokens),
    sum(cache_write_1h_tokens), count(DISTINCT fact.session_id)";

/// What was used in each bucket, in a temporary table that is small enough to group in several ways.
pub struct UsageTable<'a> {
    connection: &'a Connection,
}

pub struct Cell {
    pub group: Group,
    /// Counted from 0.
    pub bucket: usize,
    pub cost: Cost,
}

impl<'a> UsageTable<'a> {
    pub fn create(
        connection: &'a Connection,
        selection: &Selection,
        previous: Option<&Range<Timestamp>>,
        buckets: &[Timestamp],
        ends_at: Timestamp,
    ) -> Result<Self, QueryError> {
        connection.execute_batch("CREATE TEMP TABLE bucket (number BIGINT NOT NULL, starts_at BIGINT NOT NULL)")?;
        let mut appender = connection.appender_to_catalog_and_db("bucket", "temp", "main")?;
        if let Some(previous) = previous {
            appender.append_row(params![PREVIOUS, previous.start])?;
        }
        for (number, starts_at) in (PREVIOUS + 1..).zip(buckets) {
            appender.append_row(params![number, starts_at])?;
        }
        appender.flush()?;

        // A message without any model call still shows that its session was in use.
        let messages = if selection.has_models() {
            String::new()
        } else {
            format!(
                "UNION ALL BY NAME
                 SELECT occurred_at, session_id, thread_id, location_id, skill_id, false AS is_call
                 FROM message WHERE {IN_EITHER_PERIOD} {}",
                selection.of_facts()
            )
        };
        let query = format!(
            "CREATE TEMP TABLE usage AS
             SELECT bucket.number AS bucket, session_id, thread_id, location_id, skill_id, model_id,
                    count(*) FILTER (WHERE is_call) AS calls,
                    count(cost_nanodollars) AS priced_calls,
                    sum(cost_nanodollars) AS cost_nanodollars,
                    sum(input_tokens + output_tokens + cache_read_tokens + cache_write_5m_tokens
                        + cache_write_1h_tokens) FILTER (WHERE cost_nanodollars IS NULL) AS unpriced_tokens,
                    sum(input_tokens) AS input_tokens,
                    sum(output_tokens) AS output_tokens,
                    sum(thinking_tokens) AS thinking_tokens,
                    sum(cache_read_tokens) AS cache_read_tokens,
                    sum(cache_write_5m_tokens) AS cache_write_5m_tokens,
                    sum(cache_write_1h_tokens) AS cache_write_1h_tokens
             FROM (
                 SELECT occurred_at, session_id, thread_id, location_id, skill_id, model_id, true AS is_call,
                        input_tokens, output_tokens, thinking_tokens, cache_read_tokens, cache_write_5m_tokens,
                        cache_write_1h_tokens, cost_nanodollars
                 FROM model_call WHERE {IN_EITHER_PERIOD} {} {}
                 {messages}
             ) AS fact ASOF JOIN bucket ON fact.occurred_at >= bucket.starts_at
             GROUP BY bucket.number, session_id, thread_id, location_id, skill_id, model_id",
            selection.of_facts(),
            selection.of_models(),
        );
        let starts_at = buckets.first().copied().unwrap_or(ends_at);
        let previous = previous.cloned().unwrap_or(starts_at..starts_at);
        connection.execute(&query, [previous.start, previous.end, starts_at, ends_at])?;
        Ok(Self { connection })
    }

    /// Leaves active time at zero, as do the other totals here.
    pub fn period(&self) -> Result<Totals, QueryError> {
        self.total("bucket > 0")
    }

    pub fn previous_period(&self) -> Result<Totals, QueryError> {
        self.total("bucket = 0")
    }

    fn total(&self, buckets: &str) -> Result<Totals, QueryError> {
        let query = format!("SELECT {TOTALS} FROM usage AS fact WHERE {buckets}");
        Ok(self.connection.query_row(&query, [], |row| totals(row, 0))?)
    }

    /// The totals of each bucket that has any, counted from 0.
    pub fn by_bucket(&self) -> Result<HashMap<usize, Totals>, QueryError> {
        let query = format!("SELECT bucket - 1, {TOTALS} FROM usage AS fact WHERE bucket > 0 GROUP BY bucket");
        let mut statement = self.connection.prepare(&query)?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, totals(row, 1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn by_group(&self, grouping: Grouping) -> Result<HashMap<Group, Totals>, QueryError> {
        let (columns, joins) = (grouping.columns(), grouping.joins());
        let has_group = if grouping == Grouping::Model {
            "AND calls > 0"
        } else {
            ""
        };
        let query = format!(
            "SELECT {columns}, {TOTALS} FROM usage AS fact {joins} WHERE bucket > 0 {has_group} GROUP BY {columns}"
        );
        let mut statement = self.connection.prepare(&query)?;
        let rows = statement.query_map([], |row| {
            Ok((grouping.group(row)?, totals(row, grouping.column_count())?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn costs(&self, grouping: Grouping) -> Result<Vec<Cell>, QueryError> {
        let (columns, joins) = (grouping.columns(), grouping.joins());
        let query = format!(
            "SELECT {columns}, bucket - 1, sum(priced_calls), sum(cost_nanodollars), sum(unpriced_tokens)
             FROM usage AS fact {joins} WHERE bucket > 0 AND calls > 0 GROUP BY {columns}, bucket"
        );
        let mut statement = self.connection.prepare(&query)?;
        let next = grouping.column_count();
        let cells = statement.query_map([], |row| {
            Ok(Cell {
                group: grouping.group(row)?,
                bucket: row.get(next)?,
                cost: cost(row, next + 1)?,
            })
        })?;
        Ok(cells.collect::<Result<_, _>>()?)
    }
}

fn cost(row: &Row<'_>, first: usize) -> duckdb::Result<Cost> {
    let count = |column| -> duckdb::Result<u64> { Ok(row.get::<_, Option<u64>>(first + column)?.unwrap_or(0)) };
    let (priced_calls, nanodollars, unpriced_tokens) = (count(0)?, count(1)?, count(2)?);
    let is_known = priced_calls > 0 || unpriced_tokens == 0;
    Ok(Cost {
        nanodollars: is_known.then_some(nanodollars),
        unpriced_tokens,
    })
}

fn totals(row: &Row<'_>, first: usize) -> duckdb::Result<Totals> {
    let count = |column| -> duckdb::Result<u64> { Ok(row.get::<_, Option<u64>>(first + column)?.unwrap_or(0)) };
    Ok(Totals {
        usage: Usage {
            cost: cost(row, first)?,
            tokens: Tokens {
                input: count(3)?,
                output: count(4)?,
                thinking: row.get(first + 5)?,
                cache_read: count(6)?,
                cache_write_5m: count(7)?,
                cache_write_1h: count(8)?,
            },
        },
        sessions: count(9)?,
        active_ms: 0,
    })
}
