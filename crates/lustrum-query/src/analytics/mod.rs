mod activity;
mod calendar;
mod efficiency;
mod findings;
mod grouping;
mod selection;
mod sessions;
mod tools;
mod usage;

use std::{cmp::Reverse, collections::HashMap, ops::Range};

use duckdb::Connection;
use jiff::ToSpan;
use lustrum_model::{
    ActivityHeatmap, BreakdownRow, BucketSize, ConcurrentSessions, Cost, CostBucket, CostSeries, CostStack, DateRange,
    Dimension, Efficiency, EfficiencyRequest, Filter, Group, Overview, OverviewRequest, Period, PreviousPeriod, Report,
    ReportRequest, SessionPage, SessionPeak, SessionsRequest, StackBy, Timestamp, ToolDetail, ToolRequest, Totals,
    UsageReport, UsageRow,
};
use lustrum_store::Snapshot;

use crate::{QueryError, Replica};
use activity::{Activity, Level};
use calendar::Calendar;
use grouping::{Grouping, sorted};
use selection::Selection;
use usage::{Cell, Usage};

/// Some results have an entry for each day.
pub const MOST_YEARS: i16 = 100;

const LONGEST_BY_HOUR: i64 = 2;
const LONGEST_BY_DAY: i64 = 92;
const LONGEST_BY_WEEK: i64 = 731;

impl Replica {
    pub fn overview(&self, request: &OverviewRequest) -> Result<Overview, QueryError> {
        self.using_copy(|copy| {
            // Never committed, which also removes the temporary tables.
            let transaction = copy.unchecked_transaction()?;
            overview(&transaction, request)
        })
    }

    pub fn report(&self, request: &ReportRequest) -> Result<Report, QueryError> {
        self.using_copy(|copy| {
            let transaction = copy.unchecked_transaction()?;
            report(&transaction, request)
        })
    }

    pub fn sessions(&self, request: &SessionsRequest) -> Result<SessionPage, QueryError> {
        self.using_copy(|copy| {
            let transaction = copy.unchecked_transaction()?;
            sessions::sessions(&transaction, request)
        })
    }

    pub fn tool(&self, request: &ToolRequest) -> Result<ToolDetail, QueryError> {
        self.using_copy(|copy| {
            let transaction = copy.unchecked_transaction()?;
            tools::tool(&transaction, request)
        })
    }

    /// Looks up in the main database what the copy lacks. That must be as it was when the copy was last brought up to date,
    /// or else it is an error, because by now a message can have other steps and prices than in the copy. Lets go of it as
    /// soon as it can.
    pub fn efficiency(
        &self,
        request: &EfficiencyRequest,
        main_database: Snapshot<'_>,
    ) -> Result<Efficiency, QueryError> {
        if main_database.position() != self.position() {
            return Err(QueryError::OutOfStep);
        }
        self.using_copy(|copy| {
            let transaction = copy.unchecked_transaction()?;
            efficiency::efficiency(&transaction, main_database, request)
        })
    }
}

fn overview(connection: &Connection, request: &OverviewRequest) -> Result<Overview, QueryError> {
    let filter = &request.filter;
    let calendar = Calendar::new(&filter.time_zone)?;
    let recorded = recorded(connection, &calendar)?;
    let Some(period) = resolve(filter.dates, recorded)? else {
        return Ok(nothing_recorded());
    };
    let range = calendar.range(period)?;
    let bucket_size = bucket_size(period);
    let buckets = calendar.buckets(period, bucket_size)?;
    let compared = compared(&calendar, request, period, recorded)?;

    let starts_at = compared.as_ref().map_or(range.start, |compared| compared.range.start);
    let both_periods = starts_at..range.end;
    let selection = Selection::create(connection, filter, &calendar, &both_periods)?;
    let usage = Usage::read(
        connection,
        &selection,
        compared.as_ref().map(|compared| &compared.range),
        &buckets,
        range.end,
    )?;
    let levels = Activity::read(connection, &selection, &both_periods)?.levels();

    let previous = match compared {
        Some(Compared {
            period,
            stops_at,
            range,
        }) => Some(PreviousPeriod {
            period,
            stops_at,
            totals: Totals {
                active_ms: activity::active_ms(&levels, &range),
                ..usage.previous_period()?
            },
        }),
        None => None,
    };
    let breakdown = |grouping| -> Result<Vec<BreakdownRow>, QueryError> {
        let rows = sorted(usage.by_group(connection, grouping)?).into_iter();
        Ok(rows
            .map(|(group, totals)| BreakdownRow {
                group,
                usage: totals.usage,
                sessions: totals.sessions,
            })
            .collect())
    };
    let peak_size = match bucket_size {
        BucketSize::Hour => BucketSize::Hour,
        _ => BucketSize::Day,
    };
    let peak_starts = calendar.buckets(period, peak_size)?;
    let peaks = activity::peaks(&levels, &peak_starts);
    Ok(Overview {
        period: Some(period),
        totals: totals(&usage, &levels, &range)?,
        previous,
        cost_over_time: cost_series(
            bucket_size,
            &buckets,
            &usage.by_bucket()?,
            usage.costs(
                connection,
                match request.stack_by {
                    StackBy::Model => Grouping::Model,
                    StackBy::Project => Grouping::Project,
                },
            )?,
        ),
        by_project: breakdown(match filter.projects.as_slice() {
            [_] => Grouping::Branch,
            _ => Grouping::Project,
        })?,
        by_model: breakdown(Grouping::Model)?,
        by_subagent: breakdown(Grouping::Subagent)?,
        activity: activity::heatmap(&levels, &range, &calendar)?,
        concurrent_sessions: ConcurrentSessions {
            bucket_size: peak_size,
            peaks: peak_starts
                .into_iter()
                .zip(peaks)
                .map(|(starts_at, sessions)| SessionPeak { starts_at, sessions })
                .collect(),
        },
    })
}

fn nothing_recorded() -> Overview {
    Overview {
        period: None,
        totals: Totals::ZERO,
        previous: None,
        cost_over_time: CostSeries {
            bucket_size: BucketSize::Day,
            buckets: Vec::new(),
            stacks: Vec::new(),
        },
        by_project: Vec::new(),
        by_model: Vec::new(),
        by_subagent: Vec::new(),
        activity: ActivityHeatmap::default(),
        concurrent_sessions: ConcurrentSessions {
            bucket_size: BucketSize::Day,
            peaks: Vec::new(),
        },
    }
}

fn report(connection: &Connection, request: &ReportRequest) -> Result<Report, QueryError> {
    let filter = &request.filter;
    let calendar = Calendar::new(&filter.time_zone)?;
    let period = resolve(filter.dates, recorded(connection, &calendar)?)?;
    let grouping = match request.by {
        Dimension::Day => None,
        Dimension::Project => Some(Grouping::Project),
        Dimension::Branch => Some(Grouping::Branch),
        Dimension::Model => Some(Grouping::Model),
        Dimension::Skill => Some(Grouping::Skill),
        Dimension::Subagent => Some(Grouping::Subagent),
        Dimension::Tool => {
            return Ok(Report::Tools(match period {
                Some(period) => {
                    let range = calendar.range(period)?;
                    let selection = Selection::create(connection, filter, &calendar, &range)?;
                    tools::report(connection, &selection, period, &range)?
                }
                None => tools::nothing_called(),
            }));
        }
    };
    let (total, rows) = match period {
        Some(period) => usage_report(connection, filter, &calendar, period, grouping)?,
        None => (Totals::ZERO, Vec::new()),
    };
    let rows = rows.into_iter().map(|(group, totals)| UsageRow { group, totals });
    Ok(Report::Usage(UsageReport {
        period,
        total,
        rows: rows.collect(),
    }))
}

fn totals(usage: &Usage, levels: &[Level], range: &Range<Timestamp>) -> Result<Totals, QueryError> {
    Ok(Totals {
        active_ms: activity::active_ms(levels, range),
        ..usage.period()?
    })
}

fn usage_report(
    connection: &Connection,
    filter: &Filter,
    calendar: &Calendar,
    period: Period,
    grouping: Option<Grouping>,
) -> Result<(Totals, Vec<(Group, Totals)>), QueryError> {
    let range = calendar.range(period)?;
    let days = calendar.buckets(period, BucketSize::Day)?;
    let selection = Selection::create(connection, filter, calendar, &range)?;
    let usage = Usage::read(connection, &selection, None, &days, range.end)?;
    let activity = Activity::read(connection, &selection, &range)?;
    let levels = activity.levels();
    let total = totals(&usage, &levels, &range)?;

    let rows = if let Some(grouping) = grouping {
        let mut groups = usage.by_group(connection, grouping)?;
        for (group, active_ms) in activity.by_group(connection, &selection, grouping)? {
            groups.entry(group).or_insert(Totals::ZERO).active_ms = active_ms;
        }
        sorted(groups)
    } else {
        let mut used = usage.by_bucket()?;
        let active_ms = activity::active_ms_by_bucket(&levels, &days);
        let rows = days.iter().zip(active_ms);
        rows.map(|(&starts_at, active_ms)| {
            let totals = used.remove(&starts_at).unwrap_or(Totals::ZERO);
            Ok((Group::Day(calendar.date_of(starts_at)?), Totals { active_ms, ..totals }))
        })
        .collect::<Result<_, QueryError>>()?
    };
    Ok((total, rows))
}

/// Counts client requests too, which this copy holds only as model calls.
fn recorded(connection: &Connection, calendar: &Calendar) -> Result<Option<Period>, QueryError> {
    // A duration doesn't count before its turn's start, so only one without a known start can come before every turn.
    let (first, last): (Option<Timestamp>, Option<Timestamp>) = connection.query_row(
        "SELECT min(first), max(last) FROM (
             SELECT min(occurred_at) AS first, max(ended_at) AS last FROM message
             UNION ALL SELECT min(occurred_at), max(occurred_at) FROM model_call
             UNION ALL SELECT min(started_at), greatest(max(started_at), max(ended_at)) FROM tool_call
             UNION ALL SELECT min(started_at), max(started_at) FROM turn
             UNION ALL SELECT NULL, max(ended_at) FROM turn_span
             UNION ALL SELECT min(ended_at - duration_ms), NULL FROM turn_span
                       WHERE turn_id IN (SELECT id FROM turn WHERE started_at IS NULL)
             UNION ALL SELECT min(occurred_at), max(occurred_at) FROM compaction
         )",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(match (first, last) {
        (Some(first), Some(last)) => Some(Period {
            first: calendar.date_of(first)?,
            last: calendar.date_of(last)?,
        }),
        _ => None,
    })
}

fn resolve(dates: DateRange, recorded: Option<Period>) -> Result<Option<Period>, QueryError> {
    let period = match (dates.first, dates.last, recorded) {
        (Some(first), Some(last), _) => Period { first, last },
        (Some(first), None, Some(recorded)) => Period {
            first,
            last: recorded.last.max(first),
        },
        (None, Some(last), Some(recorded)) => Period {
            first: recorded.first.min(last),
            last,
        },
        (None, None, recorded) => return Ok(recorded),
        (_, _, None) => return Ok(None),
    };
    if period.first > period.last {
        return Err(QueryError::DatesOutOfOrder(period));
    }
    let first_too_late = period.first.checked_add(MOST_YEARS.years());
    if first_too_late.is_ok_and(|date| period.last >= date) {
        return Err(QueryError::PeriodTooLong);
    }
    Ok(Some(period))
}

fn days(period: Period) -> i64 {
    period.last.duration_since(period.first).as_hours() / 24 + 1
}

struct Compared {
    period: Period,
    stops_at: Option<Timestamp>,
    range: Range<Timestamp>,
}

fn compared(
    calendar: &Calendar,
    request: &OverviewRequest,
    period: Period,
    recorded: Option<Period>,
) -> Result<Option<Compared>, QueryError> {
    let length = jiff::Span::new().try_days(days(period))?;
    let first = period.first.checked_sub(length)?;
    let reaches_back = recorded.is_some_and(|recorded| recorded.first <= first);
    if request.filter.dates.first.is_none() || !reaches_back {
        return Ok(None);
    }
    let whole = Period {
        first,
        last: period.first.yesterday()?,
    };
    if !calendar.range(period)?.contains(&request.now) {
        return Ok(Some(Compared {
            period: whole,
            stops_at: None,
            range: calendar.range(whole)?,
        }));
    }
    let last = calendar.date_of(request.now)?.checked_sub(length)?;
    let stops_at = calendar.same_time_on(last, request.now)?;
    Ok(Some(Compared {
        period: Period { first, last },
        stops_at: Some(stops_at),
        range: calendar.range(whole)?.start..stops_at,
    }))
}

fn bucket_size(period: Period) -> BucketSize {
    let days = days(period);
    if days <= LONGEST_BY_HOUR {
        BucketSize::Hour
    } else if days <= LONGEST_BY_DAY {
        BucketSize::Day
    } else if days <= LONGEST_BY_WEEK {
        BucketSize::Week
    } else {
        BucketSize::Month
    }
}

fn cost_series(
    bucket_size: BucketSize,
    starts: &[Timestamp],
    totals: &HashMap<Timestamp, Totals>,
    cells: Vec<Cell>,
) -> CostSeries {
    let buckets = starts.iter().map(|&starts_at| CostBucket {
        starts_at,
        cost: totals.get(&starts_at).map_or(Cost::ZERO, |totals| totals.usage.cost),
    });
    let mut stacks: HashMap<Group, HashMap<Timestamp, Cost>> = HashMap::new();
    for cell in cells {
        let costs = stacks.entry(cell.group).or_default();
        costs.insert(cell.bucket_starts_at, cell.cost);
    }
    let mut stacks: Vec<_> = stacks
        .into_iter()
        .map(|(group, costs)| {
            let cost = |starts_at| costs.get(starts_at).copied().unwrap_or(Cost::ZERO);
            CostStack {
                group,
                costs: starts.iter().map(cost).collect(),
            }
        })
        .collect();
    stacks.sort_by_cached_key(|stack| {
        let nanodollars: u64 = stack.costs.iter().filter_map(|cost| cost.nanodollars).sum();
        let unpriced_tokens: u64 = stack.costs.iter().map(|cost| cost.unpriced_tokens).sum();
        (Reverse((nanodollars, unpriced_tokens)), stack.group.clone())
    });
    CostSeries {
        bucket_size,
        buckets: buckets.collect(),
        stacks,
    }
}
