use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

use duckdb::Connection;
use lustrum_model::{
    Direction, Project, SessionColumn, SessionKey, SessionPage, SessionRow, SessionsRequest, Timestamp, Totals,
};

use super::{
    activity::Activity,
    calendar::Calendar,
    grouping::{Grouping, id_list, project},
    recorded, resolve,
    selection::Selection,
    tools,
    usage::Usage,
};
use crate::{
    QueryError,
    rows::{self, rows},
};

rows! {
    struct Listed {
        session_id: i64,
    }
}

struct Description {
    session: SessionKey,
    title: Option<String>,
    project: Option<Project>,
    started_at: Option<Timestamp>,
}

pub fn sessions(connection: &Connection, request: &SessionsRequest) -> Result<SessionPage, QueryError> {
    let filter = &request.filter;
    let calendar = Calendar::new(&filter.time_zone)?;
    let Some(period) = resolve(filter.dates, recorded(connection, &calendar)?)? else {
        return Ok(SessionPage {
            period: None,
            total: 0,
            totals: request.with_totals.then_some(Totals::ZERO),
            rows: Vec::new(),
        });
    };
    let range = calendar.range(period)?;
    let mut selection = Selection::create(connection, filter, &calendar, &range)?;
    let usage = Usage::read(connection, &selection, None, &[range.start], range.end)?;
    let used = usage.by_session()?;
    let mut sessions = in_order(connection, request.sort_by, request.direction)?;
    sessions.retain(|session| used.contains_key(session));
    let total = sessions.len() as u64;

    let read_active_ms = |selection: &Selection| -> Result<_, QueryError> {
        Ok(Activity::read(connection, selection, &range)?.by_session())
    };
    let read_calls = |selection: &Selection| tools::by_session(connection, selection, &range);
    let everything: HashSet<_> = sessions.iter().copied().collect();
    let (totals, mut all_active_ms) = if request.with_totals {
        let activity = Activity::read(connection, &selection, &range)?;
        let totals = super::totals(&usage, &activity.levels(), &range)?;
        (Some(totals), Some(activity.by_session()))
    } else {
        (None, None)
    };
    let mut all_calls = None;
    let mut order = Order {
        sessions: &mut sessions,
        direction: request.direction,
    };
    match request.sort_by {
        SessionColumn::Title | SessionColumn::Project | SessionColumn::StartedAt => {}
        SessionColumn::Branches => {
            let branches = usage.branches(connection, &everything)?;
            order.sort_by(|session| branches.get(&session), Ord::cmp);
        }
        SessionColumn::Subagents => {
            let subagents = usage.subagents(connection, &everything)?;
            order.sort_by(|session| Some(subagents.get(&session).copied().unwrap_or(0)), Ord::cmp);
        }
        SessionColumn::Cost => order.sort_by(|session| used.get(&session)?.usage.cost.nanodollars, Ord::cmp),
        SessionColumn::Tokens => {
            order.sort_by(|session| Some(used.get(&session)?.usage.tokens.total()), Ord::cmp);
        }
        SessionColumn::CacheHitRate => {
            order.sort_by(
                |session| used.get(&session)?.usage.tokens.cache_hit_rate(),
                f64::total_cmp,
            );
        }
        SessionColumn::ActiveMs => {
            let active_ms = match &mut all_active_ms {
                Some(active_ms) => active_ms,
                none => none.insert(read_active_ms(&selection)?),
            };
            order.sort_by(|session| Some(active_ms.get(&session).copied().unwrap_or(0)), Ord::cmp);
        }
        SessionColumn::ToolCalls | SessionColumn::FailedToolCalls => {
            let calls = all_calls.insert(read_calls(&selection)?);
            let is_by_failures = request.sort_by == SessionColumn::FailedToolCalls;
            let count = |session| {
                let counts = calls.get(&session).copied().unwrap_or_default();
                Some(if is_by_failures { counts.failed } else { counts.calls })
            };
            order.sort_by(count, Ord::cmp);
        }
    }

    let page = sessions
        .into_iter()
        .skip(request.offset as usize)
        .take(request.limit as usize);
    let page: Vec<_> = page.collect();
    if page.is_empty() {
        return Ok(SessionPage {
            period: Some(period),
            total,
            totals,
            rows: Vec::new(),
        });
    }

    selection.narrow(connection, &page)?;
    let active_ms = all_active_ms.map_or_else(|| read_active_ms(&selection), Ok)?;
    let calls = all_calls.map_or_else(|| read_calls(&selection), Ok)?;
    let on_page = page.iter().copied().collect();
    let mut branches = usage.branches(connection, &on_page)?;
    let subagents = usage.subagents(connection, &on_page)?;
    let mut descriptions = descriptions(connection, &page)?;
    let row = |session| {
        let Description {
            session: key,
            title,
            project,
            started_at,
        } = descriptions.remove(&session).ok_or(QueryError::GroupNotFound)?;
        let calls = calls.get(&session).copied().unwrap_or_default();
        Ok(SessionRow {
            session: key,
            title,
            project,
            started_at,
            branches: branches.remove(&session).unwrap_or_default().into_iter().collect(),
            active_ms: active_ms.get(&session).copied().unwrap_or(0),
            usage: used.get(&session).unwrap_or(&Totals::ZERO).usage,
            tool_calls: calls.calls,
            failed_tool_calls: calls.failed,
            subagents: subagents.get(&session).copied().unwrap_or(0),
        })
    };
    Ok(SessionPage {
        period: Some(period),
        total,
        totals,
        rows: page.into_iter().map(row).collect::<Result<_, QueryError>>()?,
    })
}

/// Every session there is, by a column that describes sessions whatever the filter, and otherwise by the latest to
/// begin.
fn in_order(connection: &Connection, column: SessionColumn, direction: Direction) -> Result<Vec<i64>, QueryError> {
    let columns: &[&str] = match column {
        SessionColumn::Title => &["lower(title)"],
        SessionColumn::Project => &["lower(display_name)", "root_path", "project.host"],
        SessionColumn::StartedAt => &["first_event_at"],
        SessionColumn::Branches
        | SessionColumn::ActiveMs
        | SessionColumn::Cost
        | SessionColumn::Tokens
        | SessionColumn::CacheHitRate
        | SessionColumn::ToolCalls
        | SessionColumn::FailedToolCalls
        | SessionColumn::Subagents => &[],
    };
    let direction = match direction {
        Direction::Ascending => "ASC",
        Direction::Descending => "DESC",
    };
    let columns: String = columns
        .iter()
        .map(|column| format!("{column} {direction} NULLS LAST, "))
        .collect();
    let query = format!(
        "SELECT session.id AS session_id FROM session LEFT JOIN project ON project.id = project_id
         ORDER BY {columns} first_event_at DESC NULLS LAST, session.id DESC"
    );
    let mut sessions = Vec::new();
    rows::read(&mut connection.prepare(&query)?, [], |row: Listed| {
        sessions.push(row.session_id);
    })?;
    Ok(sessions)
}

struct Order<'a> {
    sessions: &'a mut [i64],
    direction: Direction,
}

impl Order<'_> {
    /// Leaves sessions with equal values in the order they were in, and puts those without a value last.
    fn sort_by<T>(&mut self, value: impl Fn(i64) -> Option<T>, compare: impl Fn(&T, &T) -> Ordering) {
        let direction = self.direction;
        self.sessions.sort_by(|&one, &other| match (value(one), value(other)) {
            (Some(one), Some(other)) => match direction {
                Direction::Ascending => compare(&one, &other),
                Direction::Descending => compare(&other, &one),
            },
            (one, other) => other.is_some().cmp(&one.is_some()),
        });
    }
}

fn descriptions(connection: &Connection, sessions: &[i64]) -> Result<HashMap<i64, Description>, QueryError> {
    let query = format!(
        "SELECT {}, session.id, agent_type, external_id, title, first_event_at
         FROM session LEFT JOIN project ON project.id = project_id
         WHERE session.id IN (SELECT unnest($1::BIGINT[]))",
        Grouping::Project.columns()
    );
    let mut statement = connection.prepare(&query)?;
    let first = Grouping::Project.column_count();
    let described = statement.query_map([id_list(sessions.iter().copied().map(Some))], |row| {
        let description = Description {
            project: project(row)?,
            session: SessionKey {
                agent_type: row.get(first + 1)?,
                id: row.get(first + 2)?,
            },
            title: row.get(first + 3)?,
            started_at: row.get(first + 4)?,
        };
        Ok((row.get(first)?, description))
    })?;
    Ok(described.collect::<Result<_, _>>()?)
}
