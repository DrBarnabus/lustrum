//! Each part of an overview has the same numbers as an overview filtered to that part.

use std::collections::HashMap;

use jiff::civil::Date;
use lustrum_dataset::Spec;
use lustrum_model::{
    Batch, BucketSize, Cost, DateRange, Filter, Group, Hour, Overview, SessionPage, ThreadKind, TurnSpan, Weekday,
};
use proptest::{collection::vec, prelude::*, sample::select};

use super::{
    Fixture,
    facts::{batch, main_thread},
    filtered::weekday_and_hour,
    sums::{choice, total_of, work},
    work::*,
};
use crate::Replica;

/// Hours begin at every quarter of an hour in UTC. In all but Kolkata the clocks change, by half an hour on Lord Howe.
const ZONES: [&str; 5] = [
    LONDON,
    "Asia/Kolkata",
    "America/St_Johns",
    "Pacific/Chatham",
    "Australia/Lord_Howe",
];

/// When the clocks of a zone change, or show midnight if they never do.
const CHANGES: [(&str, &str); 9] = [
    (LONDON, "2026-03-29T01:00Z"),
    (LONDON, "2026-10-25T01:00Z"),
    ("Asia/Kolkata", "2026-10-24T18:30Z"),
    ("America/St_Johns", "2026-03-08T05:30Z"),
    ("America/St_Johns", "2026-11-01T04:30Z"),
    ("Pacific/Chatham", "2026-04-04T14:00Z"),
    ("Pacific/Chatham", "2026-09-26T14:00Z"),
    ("Australia/Lord_Howe", "2026-04-04T15:00Z"),
    ("Australia/Lord_Howe", "2026-10-03T15:30Z"),
];

/// Without the conditions that lead to a part.
fn whole(filter: Filter) -> Filter {
    Filter {
        weekdays: Vec::new(),
        hours: Vec::new(),
        threads: Vec::new(),
        ..filter
    }
}

fn assert_cells_have_their_own_active_time(
    replica: &Replica,
    filter: &Filter,
    overview: &Overview,
) -> Result<(), TestCaseError> {
    let rows = Weekday::ALL.iter().zip(&overview.activity.active_ms);
    let cells = rows.flat_map(|(&weekday, hours)| (0..).zip(hours).map(move |(hour, &ms)| (weekday, hour, ms)));
    let (idle, active): (Vec<_>, Vec<_>) = cells.partition(|(.., active_ms)| *active_ms == 0);
    for (weekday, number, active_ms) in active.into_iter().chain(idle.into_iter().take(2)) {
        let of_cell = overview_of(replica, filter, |filter| {
            filter.weekdays = vec![weekday];
            filter.hours = vec![hour(number)];
        });
        prop_assert_eq!(of_cell.totals.active_ms, active_ms);
    }
    Ok(())
}

fn overview_of(replica: &Replica, filter: &Filter, change: impl FnOnce(&mut Filter)) -> Overview {
    let mut filter = filter.clone();
    change(&mut filter);
    overview(replica, filter)
}

fn assert_hourly_bars_have_their_own_cost(
    replica: &Replica,
    filter: &Filter,
    overview: &Overview,
) -> Result<(), TestCaseError> {
    let series = &overview.cost_over_time;
    if series.bucket_size != BucketSize::Hour {
        return Ok(());
    }
    let mut bars: HashMap<(Date, Hour), Vec<Cost>> = HashMap::new();
    for bucket in &series.buckets {
        let moment = jiff::Timestamp::from_millisecond(bucket.starts_at).unwrap();
        let date = moment.in_tz(&filter.time_zone).unwrap().date();
        let (_, hour) = weekday_and_hour(bucket.starts_at, &filter.time_zone);
        bars.entry((date, hour)).or_default().push(bucket.cost);
    }
    for ((date, hour), costs) in bars {
        let of_bar = overview_of(replica, filter, |filter| {
            filter.dates = DateRange {
                first: Some(date),
                last: Some(date),
            };
            filter.hours = vec![hour];
        });
        let cost = of_bar.totals.usage.cost;
        // An hour that the clocks repeat has two bars.
        prop_assert_eq!(total_of([cost]), total_of(costs.iter().copied()));
        if let [only] = costs[..] {
            prop_assert_eq!(cost, only);
        }
    }
    Ok(())
}

fn assert_rows_have_their_own_usage(
    replica: &Replica,
    filter: &Filter,
    overview: &Overview,
) -> Result<(), TestCaseError> {
    for row in &overview.by_subagent {
        let thread = match &row.group {
            Group::MainThread => ThreadKind::MainThread,
            Group::SubagentType(subagent_type) => ThreadKind::SubagentType(subagent_type.clone()),
            other => panic!("{other:?}"),
        };
        let totals = overview_of(replica, filter, |filter| filter.threads = vec![thread]).totals;
        prop_assert_eq!((totals.usage, totals.sessions), (row.usage, row.sessions));
    }
    Ok(())
}

fn assert_sessions_add_up(page: &SessionPage, overview: &Overview) -> Result<(), TestCaseError> {
    let totals = overview.totals;
    prop_assert_eq!((page.total, page.rows.len() as u64), (totals.sessions, totals.sessions));
    let costs = page.rows.iter().map(|row| row.usage.cost);
    prop_assert_eq!(total_of(costs), total_of([totals.usage.cost]));
    let tokens: u64 = page.rows.iter().map(|row| row.usage.tokens.total()).sum();
    prop_assert_eq!(tokens, totals.usage.tokens.total());
    Ok(())
}

/// `filter` can have any condition. The parts are those of the whole that is left without the ones that lead to a part.
fn assert_parts_have_their_own_numbers(replica: &Replica, filter: Filter) -> Result<(), TestCaseError> {
    let page = sessions(replica, filter.clone());
    assert_sessions_add_up(&page, &overview(replica, filter.clone()))?;

    let filter = whole(filter);
    let overview = overview(replica, filter.clone());
    assert_cells_have_their_own_active_time(replica, &filter, &overview)?;
    assert_hourly_bars_have_their_own_cost(replica, &filter, &overview)?;
    assert_rows_have_their_own_usage(replica, &filter, &overview)
}

/// How long after a change of the clocks something happens: within a millisecond of the start of an hour in some zone.
fn edge() -> impl Strategy<Value = i64> {
    (-20..20_i64, -1..=1_i64).prop_map(|(quarter, off_by)| quarter * 15 * MINUTE + off_by)
}

#[derive(Debug, Clone)]
struct Said {
    session: usize,
    /// 0 for the main thread.
    agent: usize,
    from: i64,
    to: i64,
    model: &'static str,
    input: u64,
}

prop_compose! {
    fn said_at_edges()(
        session in 0..2_usize,
        agent in 0..3_usize,
        edges in (edge(), edge()),
        model in select(vec!["model-a", "model-c"]),
        input in 0..100_u64,
    ) -> Said {
        Said { session, agent, from: edges.0.min(edges.1), to: edges.0.max(edges.1), model, input }
    }
}

/// Everything is told by how long after the change it happened. Each duration is from one moment to another.
fn work_at_edges(change: i64, said: &[Said], durations: &[(i64, i64)]) -> Batch {
    let mut work = batch("item-1");
    for session in ["session-0", "session-1"] {
        work.threads.push(subagent(agent(session, "agent-1"), Some("reviewer")));
    }
    for (number, said) in said.iter().enumerate() {
        let session = format!("session-{}", said.session);
        let thread = match said.agent {
            0 => main_thread(&session),
            number => agent(&session, &format!("agent-{number}")),
        };
        let mut message = super::work::said(
            &format!("message-{number}"),
            thread,
            "2026-01-01T00:00Z",
            "2026-01-01T00:00Z",
            vec![call(said.model, said.input, 0)],
        );
        message.occurred_at = change + said.from;
        message.ended_at = change + said.to;
        work.messages.push(message);
    }
    for (number, (one, other)) in durations.iter().enumerate() {
        work.turn_spans.push(TurnSpan {
            thread: main_thread("session-0"),
            turn: format!("turn-{number}"),
            id: format!("span-{number}"),
            ended_at: change + one.max(other),
            duration_ms: one.abs_diff(*other),
        });
    }
    work
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 8, ..ProptestConfig::default() })]

    #[test]
    fn a_part_of_any_overview_has_the_same_numbers_by_itself(
        work in work(),
        choices in vec((choice(), select(ZONES.to_vec())), 2),
    ) {
        let (_fixture, replica) = copy_of(work.batches());
        for (choice, time_zone) in &choices {
            let filter = Filter { time_zone: (*time_zone).to_owned(), ..choice.filter(&work) };
            assert_parts_have_their_own_numbers(&replica, filter)?;
        }
    }

    #[test]
    fn a_part_has_the_same_numbers_by_itself_to_the_millisecond(
        (time_zone, change) in select(CHANGES.to_vec()),
        said in vec(said_at_edges(), 1..8),
        durations in vec((edge(), edge()), 0..3),
        (days_before, days) in (0..2_i64, 1..3_i64),
        is_all_time: bool,
    ) {
        let change = at(change);
        let (_fixture, replica) = copy_of([work_at_edges(change, &said, &durations)]);
        let date = jiff::Timestamp::from_millisecond(change).unwrap().in_tz(time_zone).unwrap().date();
        let days_after = |days| date.checked_add(jiff::Span::new().days(days)).unwrap();
        let dates = if is_all_time {
            DateRange::default()
        } else {
            DateRange { first: Some(days_after(-days_before)), last: Some(days_after(days - days_before - 1)) }
        };
        assert_parts_have_their_own_numbers(&replica, Filter::new(time_zone, dates))?;
    }
}

#[test]
fn a_part_of_a_generated_dataset_has_the_same_numbers_by_itself() {
    let mut fixture = Fixture::new();
    lustrum_dataset::load(&mut fixture.store, Spec::new(3, 5_000)).unwrap();
    let (replica, _) = fixture.rebuild();
    let all_time = Filter::new(LONDON, DateRange::default());
    let last = overview(&replica, all_time.clone()).period.unwrap().last;
    let last_two_days = DateRange {
        first: Some(last.yesterday().unwrap()),
        last: Some(last),
    };
    for dates in [DateRange::default(), last_two_days] {
        let filter = Filter {
            dates,
            ..all_time.clone()
        };
        assert_parts_have_their_own_numbers(&replica, filter).unwrap();
    }
}
