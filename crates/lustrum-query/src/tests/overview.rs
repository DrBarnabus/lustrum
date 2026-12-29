//! Every expected number here is worked out by hand from the work described.

use lustrum_model::{
    Batch, BucketSize, Cost, DateRange, Filter, Group, ModelCall, OverviewRequest, Period, PreviousPeriod, ProjectKey,
    StackBy, ThreadId, ThreadKind, Tokens, Totals, Usage, Weekday,
};

use super::{
    facts::{SOURCES, batch, busy_batch, main_thread, model_call},
    work::*,
};
use crate::{QueryError, Replica};

const AUTUMN: &str = "2026-10-25";

/// The weekend on which London's clocks go back, at 01:00 UTC on Sunday. Sunday lasts from 23:00 UTC on Saturday to
/// 00:00 UTC on Monday.
pub fn weekend() -> [Batch; 2] {
    let one = || main_thread("session-1");
    let (first_agent, second_agent) = (agent("session-1", "agent-1"), agent("session-1", "agent-2"));
    let at_home = Batch {
        sessions: vec![
            session("session-0", Some("shop")),
            session("session-1", Some("shop")),
            session("session-2", Some("shop")),
            session("session-4", None),
        ],
        threads: vec![
            subagent(first_agent.clone(), Some("reviewer")),
            subagent(second_agent.clone(), Some("explorer")),
        ],
        turns: vec![
            // Works from 22:50 to 23:20, over midnight.
            turn("session-1", "turn-1", "2026-10-24T22:50Z"),
            // Works from 00:30 to 00:36 and from 00:45 to 00:46. Its recorded duration goes back 3 hours from 00:36 to
            // 21:36, over the first turn's work and an idle stretch from 23:31, but counts only from 00:30.
            turn("session-1", "turn-2", "2026-10-25T00:30Z"),
            // Works from 23:05 to 23:15.
            turn("session-2", "turn-3", "2026-10-24T23:05Z"),
        ],
        turn_spans: vec![
            span("session-1", "turn-1", "2026-10-24T23:20Z", 30),
            span("session-1", "turn-2", "2026-10-25T00:36Z", 180),
            span("session-2", "turn-3", "2026-10-24T23:15Z", 10),
        ],
        messages: vec![
            on_branch(
                "main",
                said(
                    "friday",
                    main_thread("session-0"),
                    "2026-10-23T10:00Z",
                    "2026-10-23T10:00Z",
                    vec![call("model-a", 1, 0)],
                ),
            ),
            {
                let mut saturday = model_call(100);
                saturday.tokens = Tokens {
                    input: 100,
                    output: 10,
                    thinking: Some(4),
                    cache_read: 1_000,
                    cache_write_5m: 50,
                    cache_write_1h: 20,
                };
                // 100 + 100 + 100 + 100 + 60 = 460
                in_turn(
                    "turn-1",
                    on_branch(
                        "main",
                        said(
                            "saturday",
                            one(),
                            "2026-10-24T22:52Z",
                            "2026-10-24T22:53Z",
                            vec![saturday],
                        ),
                    ),
                )
            },
            // 2 * (10 + 50) + 30 + 10 = 160
            in_turn(
                "turn-1",
                on_branch(
                    "till",
                    said(
                        "two-models",
                        one(),
                        "2026-10-24T23:10Z",
                        "2026-10-24T23:12Z",
                        vec![call("model-b", 10, 5), call("model-a", 30, 1)],
                    ),
                ),
            ),
            in_turn(
                "turn-3",
                on_branch(
                    "main",
                    said(
                        "beside",
                        main_thread("session-2"),
                        "2026-10-24T23:06Z",
                        "2026-10-24T23:07Z",
                        vec![call("model-a", 1_000, 0)],
                    ),
                ),
            ),
            // The first agent works from 23:15 to 23:22 and from 23:30 to 23:31.
            on_branch(
                "till",
                said(
                    "a-1",
                    first_agent.clone(),
                    "2026-10-24T23:15Z",
                    "2026-10-24T23:16Z",
                    vec![call("model-a", 10, 0)],
                ),
            ),
            on_branch(
                "till",
                said(
                    "a-2",
                    first_agent.clone(),
                    "2026-10-24T23:20Z",
                    "2026-10-24T23:22Z",
                    vec![call("model-a", 20, 0)],
                ),
            ),
            on_branch(
                "till",
                said(
                    "a-3",
                    first_agent,
                    "2026-10-24T23:30Z",
                    "2026-10-24T23:31Z",
                    vec![call("model-a", 30, 0)],
                ),
            ),
            // The second works from 23:18 to 23:25.
            on_branch(
                "till",
                said(
                    "b-1",
                    second_agent.clone(),
                    "2026-10-24T23:18Z",
                    "2026-10-24T23:21Z",
                    vec![call("model-a", 40, 0)],
                ),
            ),
            on_branch(
                "till",
                said(
                    "b-2",
                    second_agent,
                    "2026-10-24T23:24Z",
                    "2026-10-24T23:25Z",
                    vec![call("model-a", 50, 0)],
                ),
            ),
            {
                let mut unpriced = in_turn(
                    "turn-2",
                    on_branch(
                        "till",
                        said(
                            "unpriced",
                            one(),
                            "2026-10-25T00:31Z",
                            "2026-10-25T00:32Z",
                            vec![call("model-c", 7, 3)],
                        ),
                    ),
                );
                unpriced.tool_calls = vec![tool_call("build", "Shell", "2026-10-25T00:32Z")];
                unpriced
            },
            in_turn(
                "turn-2",
                on_branch(
                    "main",
                    said(
                        "after-a-gap",
                        one(),
                        "2026-10-25T00:45Z",
                        "2026-10-25T00:46Z",
                        vec![call("model-a", 200, 0)],
                    ),
                ),
            ),
            said(
                "monday",
                main_thread("session-4"),
                "2026-10-26T12:00Z",
                "2026-10-26T12:00Z",
                Vec::new(),
            ),
        ],
        tool_results: vec![result(
            "build",
            "2026-10-25T00:36Z",
            lustrum_model::Outcome::Succeeded,
            Some(100),
        )],
        ..batch("home-1")
    };
    // Works from 01:30 to 01:33, after the clocks have gone back, so at 01:30 local time like the second turn.
    let at_work = Batch {
        sessions: vec![session("session-3", Some("site"))],
        turns: vec![turn("session-3", "turn-4", "2026-10-25T01:30Z")],
        messages: vec![in_turn(
            "turn-4",
            said(
                "second-half-past-one",
                main_thread("session-3"),
                "2026-10-25T01:31Z",
                "2026-10-25T01:33Z",
                vec![call("model-a", 5, 0)],
            ),
        )],
        ..from_second_source("work-1")
    };
    [at_home, at_work]
}

pub fn sunday() -> Filter {
    Filter::new(LONDON, dates(AUTUMN, AUTUMN))
}

pub fn minutes(minutes: i64) -> u64 {
    (minutes * MINUTE).unsigned_abs()
}

pub fn project_key(name: &str) -> Option<ProjectKey> {
    Some(ProjectKey {
        root_path: project(name).root_path,
        host: None,
    })
}

fn heatmap_cells(overview: &lustrum_model::Overview) -> Vec<(usize, usize, u64)> {
    let mut cells = Vec::new();
    for (weekday, hours) in overview.activity.active_ms.iter().enumerate() {
        for (hour, &active_ms) in hours.iter().enumerate().filter(|(_, active_ms)| **active_ms > 0) {
            cells.push((weekday, hour, active_ms / 60_000));
        }
    }
    cells
}

#[test]
fn headline_of_a_day_that_the_clocks_make_longer() {
    let (_fixture, replica) = copy_of(weekend());
    let overview = overview(&replica, sunday());

    assert_eq!(
        overview.totals,
        Totals {
            usage: Usage {
                cost: Cost {
                    // 160 + 1000 + 10 + 20 + 30 + 40 + 50 + 200 + 5
                    nanodollars: Some(1_515),
                    unpriced_tokens: 10,
                },
                tokens: Tokens {
                    // 10 + 30 + 1000 + 150 + 7 + 200 + 5
                    input: 1_402,
                    // 5 + 1 + 3
                    output: 9,
                    ..Tokens::default()
                },
            },
            sessions: 3,
            // 23:00 to 23:25, 23:30 to 23:31, 00:30 to 00:36, 00:45 to 00:46 and 01:30 to 01:33
            active_ms: minutes(25 + 1 + 6 + 1 + 3),
        }
    );
}

#[test]
fn previous_period_has_as_many_days() {
    let (_fixture, replica) = copy_of(weekend());
    let overview = overview(&replica, Filter::new(LONDON, dates(AUTUMN, "2026-10-26")));

    // The message on Monday has no model call, but its session was still in use.
    assert_eq!(overview.totals.sessions, 4);
    assert_eq!(overview.totals.usage.cost.nanodollars, Some(1_515));
    assert_eq!(
        overview.previous,
        Some(PreviousPeriod {
            period: Period {
                first: date("2026-10-23"),
                last: date("2026-10-24"),
            },
            stops_at: None,
            totals: Totals {
                usage: Usage {
                    cost: priced(1 + 460),
                    tokens: Tokens {
                        input: 101,
                        output: 10,
                        thinking: Some(4),
                        cache_read: 1_000,
                        cache_write_5m: 50,
                        cache_write_1h: 20,
                    },
                },
                sessions: 2,
                // 22:50 to 23:00
                active_ms: minutes(10),
            },
        })
    );
}

#[test]
fn previous_period_is_left_out_without_data_that_far_back() {
    let (_fixture, replica) = copy_of(weekend());
    let previous = |first, last| overview(&replica, Filter::new(LONDON, dates(first, last))).previous;

    // The first data is from the 23rd.
    assert!(previous("2026-10-24", "2026-10-24").is_some());
    assert_eq!(previous("2026-10-24", "2026-10-25"), None);
    assert_eq!(previous("2026-10-23", "2026-10-23"), None);
}

#[test]
fn previous_period_without_any_use_is_zero_and_not_missing() {
    let (_fixture, replica) = copy_of(weekend());
    let filter = Filter {
        projects: vec![project_key("site")],
        ..Filter::new(LONDON, dates("2026-10-25", "2026-10-26"))
    };
    assert_eq!(overview(&replica, filter).previous.unwrap().totals, Totals::ZERO);
}

/// One message at each moment, which costs as much as is given with it, and a duration of 10 minutes that ends then.
fn messages_that_cost(costs: &[(&str, u64)]) -> Batch {
    let mut batch = batch("item-1");
    for &(moment, cost) in costs {
        let calls = vec![call("model-a", cost, 0)];
        let message = said(moment, main_thread("session-1"), moment, moment, calls);
        batch.messages.push(in_turn(moment, message));
        batch.turn_spans.push(span("session-1", moment, moment, 10));
    }
    batch
}

/// What a period is compared with: its dates, where it stops, its cost and its active minutes.
fn compared(replica: &Replica, filter: Filter, now: &str) -> (Period, Option<String>, Option<u64>, u64) {
    let previous = overview_at(replica, filter, at(now)).previous.unwrap();
    let stops_at = previous
        .stops_at
        .map(|at| jiff::Timestamp::from_millisecond(at).unwrap().to_string());
    let Totals { usage, active_ms, .. } = previous.totals;
    (previous.period, stops_at, usage.cost.nanodollars, active_ms / 60_000)
}

fn period(first: &str, last: &str) -> Period {
    Period {
        first: date(first),
        last: date(last),
    }
}

#[test]
fn a_period_that_is_not_over_is_compared_up_to_the_same_time_of_day() {
    // London is an hour ahead of UTC.
    let (_fixture, replica) = copy_of([messages_that_cost(&[
        ("2026-07-01T09:00:00Z", 1),
        ("2026-07-06T09:00:00Z", 10),
        ("2026-07-07T11:29:59.999Z", 100),
        // Works from 11:25 to 11:35, so half of it is before now.
        ("2026-07-07T11:35:00Z", 1_000),
        ("2026-07-08T09:00:00Z", 10_000),
    ])]);
    let now = "2026-07-08T11:30:00Z";
    let filter = |first, last| Filter::new(LONDON, dates(first, last));
    let stops_at = |moment: &str| Some(moment.to_owned());

    let today = filter("2026-07-08", "2026-07-08");
    assert_eq!(
        compared(&replica, today.clone(), now),
        (
            period("2026-07-07", "2026-07-07"),
            stops_at("2026-07-07T11:30:00Z"),
            Some(100),
            // 11:19:59.999 to 11:30
            10
        )
    );
    // Two days with today as the last, then three with today as the first.
    assert_eq!(
        compared(&replica, filter("2026-07-07", "2026-07-08"), now),
        (
            period("2026-07-05", "2026-07-06"),
            stops_at("2026-07-06T11:30:00Z"),
            Some(10),
            10
        )
    );
    assert_eq!(
        compared(&replica, filter("2026-07-08", "2026-07-10"), now),
        (
            period("2026-07-05", "2026-07-05"),
            stops_at("2026-07-05T11:30:00Z"),
            Some(0),
            0
        )
    );
    // The period starts at 23:00 UTC and the present is included from its first moment, but not from its end.
    let nothing_yet = compared(&replica, today.clone(), "2026-07-07T23:00:00Z");
    assert_eq!(nothing_yet.1, stops_at("2026-07-06T23:00:00Z"));
    assert_eq!((nothing_yet.2, nothing_yet.3), (Some(0), 0));
    for elsewhere in ["2026-07-07T22:59:59.999Z", "2026-07-08T23:00:00Z"] {
        assert_eq!(
            compared(&replica, today.clone(), elsewhere),
            (period("2026-07-07", "2026-07-07"), None, Some(1_100), 15)
        );
    }
}

#[test]
fn a_time_of_day_that_the_clocks_skipped_is_where_they_skipped_it() {
    // London's clocks went from one to two at 01:00 UTC on Sunday.
    let (_fixture, replica) = copy_of([messages_that_cost(&[
        ("2026-03-28T12:00:00Z", 1),
        ("2026-03-29T00:59:00Z", 10),
        ("2026-03-29T01:10:00Z", 100),
        ("2026-03-29T23:10:00Z", 1_000),
    ])]);
    let monday = Filter::new(LONDON, dates("2026-03-30", "2026-03-30"));
    // 01:30 in London
    let compared = compared(&replica, monday, "2026-03-30T00:30:00Z");
    assert_eq!(compared.1.as_deref(), Some("2026-03-29T01:00:00Z"));
    assert_eq!((compared.2, compared.3), (Some(10), 10));
}

#[test]
fn a_time_of_day_that_the_clocks_repeated_is_the_first() {
    // They went from two to one at 01:00 UTC on Sunday.
    let (_fixture, replica) = copy_of([messages_that_cost(&[
        ("2026-10-24T12:00:00Z", 1),
        ("2026-10-25T00:20:00Z", 10),
        ("2026-10-25T01:20:00Z", 100),
    ])]);
    let day = |day| Filter::new(LONDON, dates(day, day));
    // 01:30 in London
    let monday = compared(&replica, day("2026-10-26"), "2026-10-26T01:30:00Z");
    assert_eq!(monday.1.as_deref(), Some("2026-10-25T00:30:00Z"));
    assert_eq!(monday.2, Some(10));
}

#[test]
fn all_time_covers_everything_and_has_no_previous_period() {
    let (_fixture, replica) = copy_of(weekend());
    let overview = overview(&replica, Filter::new(LONDON, DateRange::default()));

    assert_eq!(
        overview.period,
        Some(Period {
            first: date("2026-10-23"),
            last: date("2026-10-26")
        })
    );
    assert_eq!(overview.previous, None);
    assert_eq!(overview.totals.sessions, 5);
    assert_eq!(
        overview.totals.usage.cost,
        Cost {
            nanodollars: Some(1_976),
            unpriced_tokens: 10
        }
    );
    // Sunday's, and 22:50 to 23:00
    assert_eq!(overview.totals.active_ms, minutes(36 + 10));
}

#[test]
fn the_first_day_with_data_is_not_that_of_a_duration_before_its_turn() {
    let first_day = |turns| {
        let (_fixture, replica) = copy_of([Batch {
            turns,
            // From 22:00 on Saturday
            turn_spans: vec![span("session-1", "turn-1", "2026-10-25T01:00Z", 180)],
            ..batch("item-1")
        }]);
        let overview = overview(&replica, Filter::new("UTC", DateRange::default()));
        (overview.period.unwrap(), overview.totals.active_ms)
    };
    assert_eq!(
        first_day(vec![turn("session-1", "turn-1", "2026-10-25T00:20Z")]),
        (period(AUTUMN, AUTUMN), minutes(40))
    );
    assert_eq!(first_day(Vec::new()), (period("2026-10-24", AUTUMN), minutes(180)));
}

#[test]
fn one_open_date_reaches_the_first_or_last_day_with_data() {
    let (_fixture, replica) = copy_of(weekend());
    let period = |first: Option<&str>, last: Option<&str>| {
        let dates = DateRange {
            first: first.map(date),
            last: last.map(date),
        };
        let period = overview(&replica, Filter::new(LONDON, dates)).period.unwrap();
        (period.first.to_string(), period.last.to_string())
    };
    let days = |first: &str, last: &str| (first.to_owned(), last.to_owned());

    assert_eq!(period(Some("2026-10-24"), None), days("2026-10-24", "2026-10-26"));
    assert_eq!(period(None, Some("2026-10-24")), days("2026-10-23", "2026-10-24"));
    assert_eq!(period(Some("2027-01-01"), None), days("2027-01-01", "2027-01-01"));
    assert_eq!(period(None, Some("2020-01-01")), days("2020-01-01", "2020-01-01"));
}

#[test]
fn a_repeated_hour_has_its_own_bucket() {
    let (_fixture, replica) = copy_of(weekend());
    let series = overview(&replica, sunday()).cost_over_time;

    assert_eq!(series.bucket_size, BucketSize::Hour);
    let starts: Vec<_> = series.buckets.iter().map(|bucket| bucket.starts_at).collect();
    let expected: Vec<_> = (0..25)
        .map(|hour| at("2026-10-24T23:00Z") + hour * 60 * MINUTE)
        .collect();
    assert_eq!(starts, expected);

    let costs: Vec<_> = series.buckets.iter().map(|bucket| bucket.cost).collect();
    let mut expected = vec![Cost::ZERO; 25];
    expected[0] = priced(160 + 1_000 + 150);
    expected[1] = Cost {
        nanodollars: Some(200),
        unpriced_tokens: 10,
    };
    expected[2] = priced(5);
    assert_eq!(costs, expected);

    let stacks: Vec<_> = series
        .stacks
        .iter()
        .map(|stack| (stack.group.clone(), stack.costs[..4].to_vec(), stack.costs.len()))
        .collect();
    let model = |name: &str| Group::Model(Some(name.to_owned()));
    assert_eq!(
        stacks,
        [
            // 30 + 10 of the message with two models
            (
                model("model-a"),
                vec![priced(1_190), priced(200), priced(5), Cost::ZERO],
                25
            ),
            (
                model("model-b"),
                vec![priced(120), Cost::ZERO, Cost::ZERO, Cost::ZERO],
                25
            ),
            (
                model("model-c"),
                vec![Cost::ZERO, unpriced(10), Cost::ZERO, Cost::ZERO],
                25
            ),
        ]
    );
}

#[test]
fn a_bucket_with_only_unpriced_usage_has_no_cost() {
    let (_fixture, replica) = copy_of(weekend());
    let filter = Filter {
        models: vec![Some("model-c".to_owned())],
        ..sunday()
    };
    let overview = overview(&replica, filter);

    assert_eq!(overview.totals.usage.cost, unpriced(10));
    let costs: Vec<_> = overview
        .cost_over_time
        .buckets
        .iter()
        .map(|bucket| bucket.cost)
        .collect();
    assert_eq!(costs[..3], [Cost::ZERO, unpriced(10), Cost::ZERO]);
}

#[test]
fn a_call_without_tokens_or_a_price_is_not_unpriced_usage() {
    let at_noon = |id: &str, calls| {
        let noon = "2026-10-25T12:00Z";
        said(id, main_thread("session-1"), noon, noon, calls)
    };
    let nothing = || call("model-c", 0, 0);
    let cost_of = |calls| {
        let (_fixture, replica) = copy_of([Batch {
            messages: vec![at_noon("message-1", calls)],
            ..batch("item-1")
        }]);
        let overview = overview(&replica, sunday());
        let series = overview.cost_over_time;
        // The clocks repeat an hour in the morning.
        let noon = 13;
        assert_eq!(series.buckets[noon].cost, overview.totals.usage.cost);
        let of_model_c = series.stacks.last().unwrap().costs[noon];
        (overview.totals.usage.cost, of_model_c)
    };
    assert_eq!(cost_of(vec![nothing()]), (Cost::ZERO, Cost::ZERO));
    assert_eq!(cost_of(vec![call("model-a", 5, 0), nothing()]), (priced(5), Cost::ZERO));
    let two_unpriced = vec![nothing(), call("model-c", 5, 0)];
    assert_eq!(cost_of(two_unpriced), (unpriced(5), unpriced(5)));
    let two_models = vec![nothing(), call("model-d", 5, 0)];
    assert_eq!(cost_of(two_models), (unpriced(5), Cost::ZERO));
}

#[test]
fn series_can_be_stacked_by_project() {
    let (_fixture, replica) = copy_of(weekend());
    let request = OverviewRequest {
        filter: Filter::new(LONDON, dates("2026-10-23", "2026-10-26")),
        stack_by: StackBy::Project,
        now: much_later(),
    };
    let series = replica.overview(&request).unwrap().cost_over_time;

    assert_eq!(series.bucket_size, BucketSize::Day);
    let sunday = Cost {
        nanodollars: Some(1_510),
        unpriced_tokens: 10,
    };
    let stacks: Vec<_> = series
        .stacks
        .into_iter()
        .map(|stack| (stack.group, stack.costs))
        .collect();
    assert_eq!(
        stacks,
        [
            (
                Group::Project(Some(project("shop"))),
                vec![priced(1), priced(460), sunday, Cost::ZERO]
            ),
            (
                Group::Project(Some(project("site"))),
                vec![Cost::ZERO, Cost::ZERO, priced(5), Cost::ZERO]
            ),
        ]
    );
}

#[test]
fn breakdowns_of_a_day() {
    let (_fixture, replica) = copy_of(weekend());
    let overview = overview(&replica, sunday());

    let shop = Cost {
        nanodollars: Some(1_510),
        unpriced_tokens: 10,
    };
    assert_eq!(
        costs_and_sessions(&overview.by_project),
        [
            (Group::Project(Some(project("shop"))), shop, 2),
            (Group::Project(Some(project("site"))), priced(5), 1),
        ]
    );
    assert_eq!(
        costs_and_sessions(&overview.by_model),
        [
            (Group::Model(Some("model-a".to_owned())), priced(1_395), 3),
            (Group::Model(Some("model-b".to_owned())), priced(120), 1),
            (Group::Model(Some("model-c".to_owned())), unpriced(10), 1),
        ]
    );
    let main_threads = Cost {
        nanodollars: Some(1_365),
        unpriced_tokens: 10,
    };
    assert_eq!(
        costs_and_sessions(&overview.by_subagent),
        [
            (Group::MainThread, main_threads, 3),
            (Group::SubagentType(Some("explorer".to_owned())), priced(90), 1),
            (Group::SubagentType(Some("reviewer".to_owned())), priced(60), 1),
        ]
    );
}

#[test]
fn a_recorded_total_without_a_model_adds_no_model_with_an_empty_name() {
    let noon = "2026-10-25T12:00Z";
    let calls = vec![
        call("model-a", 5, 0),
        ModelCall {
            model: None,
            ..call("", 3, 0)
        },
    ];
    let mut work = Batch {
        messages: vec![said("message-1", main_thread("session-1"), noon, noon, calls)],
        recorded_totals: busy_batch().recorded_totals,
        ..batch("item-1")
    };
    work.recorded_totals[0].usage[0].model = None;
    let (_fixture, replica) = copy_of([work]);

    let query = "SELECT count(*) FROM recorded_total JOIN model ON model.id = model_id WHERE name IS NULL";
    let unnamed: i64 = replica.connection.query_row(query, [], |row| row.get(0)).unwrap();
    assert_eq!(unnamed, 1);
    let empty: i64 = replica
        .connection
        .query_row("SELECT count(*) FROM model WHERE name = ''", [], |row| row.get(0))
        .unwrap();
    assert_eq!(empty, 0);

    assert_eq!(
        costs_and_sessions(&overview(&replica, sunday()).by_model),
        [
            (Group::Model(Some("model-a".to_owned())), priced(5), 1),
            (Group::Model(None), unpriced(3), 1),
        ]
    );
    let cost_of = |model: Option<&str>| {
        let models = vec![model.map(str::to_owned)];
        let filter = Filter { models, ..sunday() };
        overview(&replica, filter).totals.usage.cost
    };
    assert_eq!(cost_of(None), unpriced(3));
    assert_eq!(cost_of(Some("")), Cost::ZERO);
}

#[test]
fn one_project_is_broken_down_by_branch() {
    let (_fixture, replica) = copy_of(weekend());
    let with_projects = |projects| {
        let filter = Filter { projects, ..sunday() };
        costs_and_sessions(&overview(&replica, filter).by_project)
    };
    let branch = |name: &str| Group::Branch {
        project: Some(project("shop")),
        branch: Some(name.to_owned()),
    };

    let till = Cost {
        nanodollars: Some(310),
        unpriced_tokens: 10,
    };
    // Session 1 is on both branches, so it is in both rows.
    assert_eq!(
        with_projects(vec![project_key("shop")]),
        [(branch("main"), priced(1_200), 2), (branch("till"), till, 1)]
    );
    let both = with_projects(vec![project_key("shop"), project_key("site")]);
    assert!(matches!(both[0].0, Group::Project(_)));
}

#[test]
fn activity_of_a_repeated_hour_is_added_up() {
    let (_fixture, replica) = copy_of(weekend());
    // 23:00 to 23:25 and 23:30 to 23:31 are in the first hour. 00:30 to 00:36, 00:45 to 00:46 and 01:30 to 01:33 are
    // all after one o'clock.
    assert_eq!(heatmap_cells(&overview(&replica, sunday())), [(6, 0, 26), (6, 1, 10)]);
}

#[test]
fn concurrent_sessions_do_not_include_one_sessions_own_subagents() {
    let (_fixture, replica) = copy_of(weekend());
    let peaks = |filter| {
        let sessions = overview(&replica, filter).concurrent_sessions;
        let peaks: Vec<_> = sessions.peaks.iter().map(|peak| peak.sessions).collect();
        (sessions.bucket_size, peaks)
    };

    let mut hours = vec![0; 25];
    hours[..3].copy_from_slice(&[2, 1, 1]);
    assert_eq!(peaks(sunday()), (BucketSize::Hour, hours));
    let days = Filter::new(LONDON, dates("2026-10-23", "2026-10-26"));
    assert_eq!(peaks(days), (BucketSize::Day, vec![0, 1, 2, 0]));
}

#[test]
fn a_session_that_takes_over_from_another_is_not_concurrent_with_it() {
    let (_fixture, replica) = copy_of([Batch {
        turn_spans: vec![
            span("session-1", "turn-1", "2026-10-25T12:10Z", 10),
            span("session-2", "turn-2", "2026-10-25T12:20Z", 10),
        ],
        ..batch("item-1")
    }]);
    let overview = overview(&replica, sunday());
    assert_eq!(overview.totals.active_ms, minutes(20));
    let highest = overview
        .concurrent_sessions
        .peaks
        .iter()
        .map(|peak| peak.sessions)
        .max();
    assert_eq!(highest, Some(1));
}

#[test]
fn a_day_that_the_clocks_make_shorter() {
    // London's clocks go forward at 01:00 UTC, so the day ends at 23:00 UTC.
    let work = Batch {
        sessions: vec![session("session-1", None)],
        turns: vec![
            turn("session-1", "early", "2026-03-29T00:50Z"),
            turn("session-1", "late", "2026-03-29T22:50Z"),
        ],
        turn_spans: vec![
            span("session-1", "early", "2026-03-29T01:15Z", 25),
            span("session-1", "late", "2026-03-29T23:20Z", 30),
        ],
        messages: [
            ("last-on-sunday", "2026-03-29T22:59:59.999Z"),
            ("first-on-monday", "2026-03-29T23:00Z"),
        ]
        .map(|(id, moment)| {
            let input = if id == "last-on-sunday" { 3 } else { 4 };
            in_turn(
                "late",
                said(
                    id,
                    main_thread("session-1"),
                    moment,
                    moment,
                    vec![call("model-a", input, 0)],
                ),
            )
        })
        .to_vec(),
        ..batch("item-1")
    };
    let (_fixture, replica) = copy_of([work]);
    let day = |day| overview(&replica, Filter::new(LONDON, dates(day, day)));

    let sunday = day("2026-03-29");
    assert_eq!(sunday.cost_over_time.buckets.len(), 23);
    assert_eq!(sunday.totals.usage.cost, priced(3));
    assert_eq!(sunday.totals.active_ms, minutes(25 + 10));
    // There is no hour from one to two.
    assert_eq!(heatmap_cells(&sunday), [(6, 0, 10), (6, 2, 15), (6, 23, 10)]);

    let monday = day("2026-03-30");
    assert_eq!(monday.cost_over_time.buckets.len(), 24);
    assert_eq!(monday.totals.usage.cost, priced(4));
    assert_eq!(heatmap_cells(&monday), [(0, 0, 20)]);
    assert_eq!(monday.previous.unwrap().totals.usage.cost, priced(3));
}

#[test]
fn weeks_start_on_monday_and_months_on_the_first() {
    let (_fixture, replica) = copy_of(weekend());
    let series = |first, last| {
        let series = overview(&replica, Filter::new("UTC", dates(first, last))).cost_over_time;
        let starts = series.buckets.iter().map(|bucket| {
            let start = jiff::Timestamp::from_millisecond(bucket.starts_at).unwrap();
            start.to_string().replace("T00:00:00Z", "")
        });
        let known = series.buckets.iter().filter(|bucket| bucket.cost != Cost::ZERO).count();
        (series.bucket_size, starts.collect::<Vec<_>>(), known)
    };

    let (size, days, _) = series("2026-08-01", "2026-10-31");
    assert_eq!((size, days.len()), (BucketSize::Day, 92));

    let (size, weeks, with_cost) = series("2026-07-31", "2026-10-31");
    assert_eq!((size, weeks.len(), with_cost), (BucketSize::Week, 14, 1));
    assert_eq!(weeks[..3], ["2026-07-31", "2026-08-03", "2026-08-10"]);
    assert_eq!(weeks[13], "2026-10-26");

    let (size, months, with_cost) = series("2024-10-15", "2026-10-31");
    assert_eq!((size, months.len(), with_cost), (BucketSize::Month, 25, 1));
    assert_eq!(months[..2], ["2024-10-15", "2024-11-01"]);
}

#[test]
fn a_database_without_data_has_zeros_and_no_previous_period() {
    let (_fixture, replica) = copy_of([]);

    let month = overview(&replica, Filter::new(LONDON, dates("2026-10-01", "2026-10-30")));
    assert_eq!(month.totals, Totals::ZERO);
    assert_eq!(month.previous, None);
    assert_eq!(month.cost_over_time.buckets.len(), 30);
    assert!(
        month
            .cost_over_time
            .buckets
            .iter()
            .all(|bucket| bucket.cost == Cost::ZERO)
    );
    assert_eq!(month.concurrent_sessions.peaks.len(), 30);
    assert!(month.by_project.is_empty() && month.by_model.is_empty() && month.by_subagent.is_empty());

    let everything = overview(&replica, all_time());
    assert_eq!((everything.period, everything.totals), (None, Totals::ZERO));
    let of_an_hour = Filter::new(LONDON, dates("2026-10-01", "2026-10-30"));
    assert_eq!(numbers(&replica, in_hours(&[], &[9], of_an_hour)), NOTHING);
}

fn cost_with(replica: &Replica, change: impl FnOnce(&mut Filter)) -> (Option<u64>, u64, u64) {
    let mut filter = sunday();
    change(&mut filter);
    numbers(replica, filter)
}

#[test]
fn filters_apply_to_cost_sessions_and_active_time() {
    let (_fixture, replica) = copy_of(weekend());
    let named = |name: &str| vec![Some(name.to_owned())];

    assert_eq!(
        cost_with(&replica, |filter| filter.projects = vec![project_key("site")]),
        (Some(5), 1, 3)
    );
    assert_eq!(
        cost_with(&replica, |filter| filter.sources = vec![SOURCES[1].to_owned()]),
        (Some(5), 1, 3)
    );
    assert_eq!(
        cost_with(&replica, |filter| filter.branches = vec![None]),
        (Some(5), 1, 3)
    );
    // From 23:10, when the message on it begins, to 23:25, then 23:30 to 23:31 and 00:30 to 00:36.
    assert_eq!(
        cost_with(&replica, |filter| filter.branches = named("till")),
        (Some(310), 1, 15 + 1 + 6)
    );
    // The message to both models belongs to each of them, from 23:10 to the end of the turn at 23:20.
    assert_eq!(
        cost_with(&replica, |filter| filter.models = named("model-b")),
        (Some(120), 1, 10)
    );
    assert_eq!(
        cost_with(&replica, |filter| filter.models = named("model-c")),
        (None, 1, 6)
    );
    // Only what matches both.
    assert_eq!(
        cost_with(&replica, |filter| {
            filter.models = named("model-b");
            filter.branches = named("main");
        }),
        (Some(0), 0, 0)
    );
    assert_eq!(
        cost_with(&replica, |filter| filter.models = named("model-z")),
        (Some(0), 0, 0)
    );
}

fn all_time() -> Filter {
    Filter::new(LONDON, DateRange::default())
}

/// Cost, sessions and active minutes.
fn numbers(replica: &Replica, filter: Filter) -> (Option<u64>, u64, u64) {
    numbers_of(&overview(replica, filter).totals)
}

fn numbers_of(totals: &Totals) -> (Option<u64>, u64, u64) {
    (
        totals.usage.cost.nanodollars,
        totals.sessions,
        totals.active_ms / 60_000,
    )
}

pub fn in_hours(weekdays: &[Weekday], hours: &[u8], filter: Filter) -> Filter {
    Filter {
        weekdays: weekdays.to_vec(),
        hours: hours.iter().copied().map(hour).collect(),
        ..filter
    }
}

pub fn of_threads(threads: &[ThreadKind], filter: Filter) -> Filter {
    Filter {
        threads: threads.to_vec(),
        ..filter
    }
}

pub fn of_type(name: &str) -> ThreadKind {
    ThreadKind::SubagentType(Some(name.to_owned()))
}

const NOTHING: (Option<u64>, u64, u64) = (Some(0), 0, 0);

#[test]
fn work_over_midnight_is_divided_between_the_weekdays_and_hours() {
    let (_fixture, replica) = copy_of(weekend());
    let of = |weekdays: &[Weekday], hours: &[u8]| numbers(&replica, in_hours(weekdays, hours, all_time()));

    // 22:50 to 23:00
    let saturday = (Some(460), 1, 10);
    assert_eq!(of(&[Weekday::Saturday], &[]), saturday);
    assert_eq!(of(&[], &[23]), saturday);
    assert_eq!(of(&[Weekday::Saturday], &[23]), saturday);
    // 23:00 to 23:25 and 23:30 to 23:31
    let after_midnight = (Some(160 + 1_000 + 150), 2, 26);
    assert_eq!(of(&[], &[0]), after_midnight);
    assert_eq!(of(&[Weekday::Sunday], &[0]), after_midnight);
    assert_eq!(of(&[Weekday::Saturday], &[0]), NOTHING);
    assert_eq!(of(&[Weekday::Sunday], &[23]), NOTHING);

    assert_eq!(of(&[Weekday::Sunday], &[]), numbers(&replica, sunday()));
    // The hour from ten to eleven UTC on Friday
    assert_eq!(of(&[Weekday::Friday], &[11]), (Some(1), 1, 0));
    assert_eq!(of(&[Weekday::Friday], &[10]), NOTHING);
    // Any of the weekdays goes with any of the hours.
    let several = of(&[Weekday::Saturday, Weekday::Sunday], &[23, 1]);
    assert_eq!(several, (Some(460 + 200 + 5), 2, 10 + 10));
}

#[test]
fn an_hour_that_the_clocks_repeat_counts_both_times() {
    let (_fixture, replica) = copy_of(weekend());
    let repeated = overview(&replica, in_hours(&[], &[1], sunday()));
    assert_eq!(
        repeated.totals.usage.cost,
        Cost {
            nanodollars: Some(200 + 5),
            unpriced_tokens: 10
        }
    );
    assert_eq!(repeated.totals.sessions, 2);
    assert_eq!(repeated.totals.active_ms, minutes(6 + 1 + 3));
    assert_eq!(heatmap_cells(&repeated), [(6, 1, 10)]);
    let costs = repeated.cost_over_time.buckets.iter().map(|bucket| bucket.cost);
    let costs: Vec<_> = costs.take(4).collect();
    let first = Cost {
        nanodollars: Some(200),
        unpriced_tokens: 10,
    };
    assert_eq!(costs, [Cost::ZERO, first, priced(5), Cost::ZERO]);
}

#[test]
fn an_hour_that_the_clocks_skip_has_nothing() {
    // London's clocks go from one to two at 01:00 UTC.
    let at_one = "2026-03-29T01:00Z";
    let (_fixture, replica) = copy_of([Batch {
        turns: vec![turn("session-1", "turn-1", "2026-03-29T00:50Z")],
        turn_spans: vec![span("session-1", "turn-1", "2026-03-29T01:15Z", 25)],
        messages: vec![in_turn(
            "turn-1",
            said(
                "message-1",
                main_thread("session-1"),
                at_one,
                at_one,
                vec![call("model-a", 7, 0)],
            ),
        )],
        ..batch("item-1")
    }]);
    let of_hour = |hour| numbers(&replica, in_hours(&[Weekday::Sunday], &[hour], all_time()));
    assert_eq!(
        [0, 1, 2, 3].map(of_hour),
        [(Some(0), 0, 10), NOTHING, (Some(7), 1, 15), NOTHING]
    );
}

#[test]
fn hours_are_those_of_a_time_zone_half_an_hour_away() {
    let (_fixture, replica) = copy_of(weekend());
    let of_hour = |hour| {
        let all_time = Filter::new("Asia/Kolkata", DateRange::default());
        numbers(&replica, in_hours(&[Weekday::Sunday], &[hour], all_time))
    };
    // From 22:30 to 23:30 UTC, with work from 22:50 to 23:25
    assert_eq!(of_hour(4), (Some(460 + 160 + 1_000 + 10 + 20 + 40 + 50), 2, 35));
    // To 00:30, with work from 23:30 to 23:31
    assert_eq!(of_hour(5), (Some(30), 1, 1));
}

#[test]
fn work_that_reaches_into_an_hour_is_active_there_without_a_session() {
    let written = |id: &str, moment: &str| {
        in_turn(
            "turn-1",
            said(
                id,
                main_thread("session-1"),
                moment,
                moment,
                vec![call("model-a", 1, 0)],
            ),
        )
    };
    let (_fixture, replica) = copy_of([Batch {
        turn_spans: vec![span("session-1", "turn-1", "2026-10-26T12:10Z", 80)],
        messages: vec![
            on_branch("main", written("first", "2026-10-26T10:55Z")),
            on_branch("till", written("second", "2026-10-26T12:05Z")),
        ],
        ..batch("item-1")
    }]);
    let on_monday = |hours: &[u8]| in_hours(&[Weekday::Monday], hours, all_time());
    assert_eq!(numbers(&replica, on_monday(&[10])), (Some(1), 1, 10));
    assert_eq!(numbers(&replica, on_monday(&[11])), (Some(0), 0, 60));
    assert_eq!(numbers(&replica, on_monday(&[12])), (Some(1), 1, 10));
    assert_eq!(sessions(&replica, on_monday(&[11])).total, 0);
    // It belongs to the message at or before it, though that started in another hour.
    let on_main = |hours| Filter {
        branches: vec![Some("main".to_owned())],
        ..on_monday(hours)
    };
    assert_eq!(numbers(&replica, on_main(&[11])), (Some(0), 0, 60));
    assert_eq!(numbers(&replica, on_main(&[12])), (Some(0), 0, 5));
}

#[test]
fn a_kind_of_thread_has_only_its_own_work() {
    let (_fixture, replica) = copy_of(weekend());
    let of = |threads: &[ThreadKind]| numbers(&replica, of_threads(threads, sunday()));

    // 23:00 to 23:20, 00:30 to 00:36, 00:45 to 00:46 and 01:30 to 01:33
    assert_eq!(of(&[ThreadKind::MainThread]), (Some(1_365), 3, 20 + 6 + 1 + 3));
    // 23:15 to 23:22 and 23:30 to 23:31
    assert_eq!(of(&[of_type("reviewer")]), (Some(60), 1, 7 + 1));
    // 23:18 to 23:25
    assert_eq!(of(&[of_type("explorer")]), (Some(90), 1, 7));
    assert_eq!(of(&[of_type("reviewer"), of_type("explorer")]), (Some(150), 1, 10 + 1));
    assert_eq!(of(&[ThreadKind::SubagentType(None)]), NOTHING);
    assert_eq!(of(&[of_type("main")]), NOTHING);
}

#[test]
fn a_nested_subagent_and_one_of_unknown_type_are_of_their_own_kind() {
    let threads = [
        (main_thread("session-1"), 1),
        (agent("session-1", "outer"), 10),
        (agent("session-1", "inner"), 100),
        (agent("session-2", "unknown"), 1_000),
    ];
    let messages = threads.map(|(thread, cost)| {
        let (from, to) = ("2026-10-26T12:00Z", "2026-10-26T12:01Z");
        let id = format!("message-{cost}");
        said(&id, thread, from, to, vec![call("model-a", cost, 0)])
    });
    let mut inner = subagent(agent("session-1", "inner"), Some("explorer"));
    inner.parent = Some(ThreadId::Subagent("outer".to_owned()));
    let (_fixture, replica) = copy_of([Batch {
        threads: vec![subagent(agent("session-1", "outer"), Some("reviewer")), inner],
        messages: messages.to_vec(),
        ..batch("item-1")
    }]);
    let cost_of = |threads: &[ThreadKind]| numbers(&replica, of_threads(threads, all_time())).0;
    assert_eq!(cost_of(&[ThreadKind::MainThread]), Some(1));
    assert_eq!(cost_of(&[of_type("reviewer")]), Some(10));
    assert_eq!(cost_of(&[of_type("explorer")]), Some(100));
    assert_eq!(cost_of(&[ThreadKind::SubagentType(None)]), Some(1_000));
    assert_eq!(
        cost_of(&[ThreadKind::MainThread, ThreadKind::SubagentType(None)]),
        Some(1_001)
    );
}

#[test]
fn hours_and_threads_hold_together_with_every_other_condition() {
    let (_fixture, replica) = copy_of(weekend());
    let midnight = |change: fn(&mut Filter)| {
        let mut filter = in_hours(&[Weekday::Sunday], &[0], all_time());
        change(&mut filter);
        numbers(&replica, filter)
    };
    // 23:10 to 23:25 and 23:30 to 23:31
    assert_eq!(
        midnight(|filter| filter.branches = vec![Some("till".to_owned())]),
        (Some(160 + 150), 1, 16)
    );
    assert_eq!(
        midnight(|filter| {
            filter.branches = vec![Some("till".to_owned())];
            filter.threads = vec![ThreadKind::MainThread];
        }),
        (Some(160), 1, 10)
    );
    assert_eq!(
        midnight(|filter| filter.threads = vec![ThreadKind::MainThread]),
        (Some(1_160), 2, 20)
    );
    assert_eq!(
        midnight(|filter| filter.models = vec![Some("model-b".to_owned())]),
        (Some(120), 1, 10)
    );
    assert_eq!(midnight(|filter| filter.projects = vec![project_key("site")]), NOTHING);
    assert_eq!(
        midnight(|filter| filter.sources = vec![SOURCES[0].to_owned()]),
        (Some(1_310), 2, 26)
    );
    assert_eq!(
        midnight(|filter| {
            filter.threads = vec![of_type("reviewer")];
            filter.branches = vec![Some("main".to_owned())];
        }),
        NOTHING
    );
}

#[test]
fn the_previous_period_has_the_same_conditions() {
    let (_fixture, replica) = copy_of(weekend());
    let two_days = || Filter::new(LONDON, dates(AUTUMN, "2026-10-26"));
    let previous = |filter| numbers_of(&overview(&replica, filter).previous.unwrap().totals);

    assert_eq!(previous(two_days()), (Some(461), 2, 10));
    assert_eq!(previous(in_hours(&[], &[23], two_days())), (Some(460), 1, 10));
    assert_eq!(previous(in_hours(&[], &[11], two_days())), (Some(1), 1, 0));
    assert_eq!(previous(in_hours(&[Weekday::Friday], &[], two_days())), (Some(1), 1, 0));
    assert_eq!(previous(in_hours(&[], &[0], two_days())), NOTHING);
    assert_eq!(
        previous(of_threads(&[ThreadKind::MainThread], two_days())),
        (Some(461), 2, 10)
    );
    assert_eq!(previous(of_threads(&[of_type("reviewer")], two_days())), NOTHING);
}

#[test]
fn a_filter_is_never_read_as_sql() {
    let (_fixture, replica) = copy_of(weekend());
    let name = "x' OR true --".to_owned();
    let nothing = (Some(0), 0, 0);
    assert_eq!(
        cost_with(&replica, |filter| filter.models = vec![Some(name.clone())]),
        nothing
    );
    assert_eq!(
        cost_with(&replica, |filter| filter.branches = vec![Some(name.clone())]),
        nothing
    );
    assert_eq!(
        cost_with(&replica, |filter| filter.worktrees = vec![Some(name.clone())]),
        nothing
    );
    assert_eq!(
        cost_with(&replica, |filter| filter.sources = vec![name.clone()]),
        nothing
    );
    assert_eq!(
        cost_with(&replica, |filter| filter.threads = vec![of_type(&name)]),
        nothing
    );
}

#[test]
fn a_withdrawn_call_is_no_longer_counted() {
    let with_calls = |calls: usize, reading: u32| Batch {
        reading,
        sessions: vec![session("session-1", Some("shop"))],
        messages: vec![said(
            "message-1",
            main_thread("session-1"),
            "2026-10-25T12:00Z",
            "2026-10-25T12:01Z",
            vec![call("model-a", 7, 0), call("model-c", 9, 0)][..calls].to_vec(),
        )],
        ..batch("item-1")
    };
    let (mut fixture, mut replica) = copy_of([with_calls(2, 0)]);
    let both = overview(&replica, sunday());
    assert_eq!(
        both.totals.usage.cost,
        Cost {
            nanodollars: Some(7),
            unpriced_tokens: 9
        }
    );
    assert_eq!(both.by_model.len(), 2);

    fixture.store.apply(&with_calls(1, 1)).unwrap();
    replica.catch_up(&mut fixture.reader()).unwrap();
    let one = overview(&replica, sunday());
    assert_eq!(one.totals.usage.cost, priced(7));
    assert_eq!(
        costs_and_sessions(&one.by_model),
        [(Group::Model(Some("model-a".to_owned())), priced(7), 1)]
    );
}

#[test]
fn an_error_does_not_quote_the_database() {
    let (_fixture, replica) = copy_of(weekend());
    replica
        .connection
        .execute_batch("ALTER TABLE project RENAME COLUMN root_path TO secret_path")
        .unwrap();
    let error = try_overview(&replica, sunday(), much_later()).unwrap_err();
    assert!(matches!(&error, QueryError::DuckDb(error) if error.kind() == "Binder Error"));
    let shown = format!("{error} {error:?} {}", std::error::Error::source(&error).unwrap());
    assert!(
        !shown.contains("root_path") && !shown.contains("secret_path"),
        "{shown}"
    );
}

#[test]
fn a_request_that_cannot_be_answered_is_refused() {
    let (_fixture, replica) = copy_of(weekend());
    let error = |zone: &str, first, last| {
        try_overview(&replica, Filter::new(zone, dates(first, last)), much_later()).unwrap_err()
    };

    for zone in ["Europe/Londinium", "", "Etc/Unknown"] {
        assert!(matches!(error(zone, AUTUMN, AUTUMN), QueryError::UnknownTimeZone(name) if name == zone));
    }
    assert!(matches!(
        error(LONDON, "2026-10-26", AUTUMN),
        QueryError::DatesOutOfOrder(_)
    ));
    assert!(matches!(
        error(LONDON, "9999-12-31", "9999-12-31"),
        QueryError::DateOutOfRange(_)
    ));

    for (first, last) in [("1926-10-25", AUTUMN), ("0001-01-01", "9999-12-31")] {
        assert!(matches!(error(LONDON, first, last), QueryError::PeriodTooLong));
    }
    let hundred_years = Filter::new(LONDON, dates("1926-10-26", AUTUMN));
    assert_eq!(overview(&replica, hundred_years).totals.sessions, 4);

    // The copy is still usable, and holds nothing back from an earlier request.
    assert_eq!(overview(&replica, sunday()), overview(&replica, sunday()));
}
