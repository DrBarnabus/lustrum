//! Every expected number here is worked out by hand from the work described.

use lustrum_model::{
    Batch, Cost, DateRange, Dimension, Filter, Group, Outcome, ResultSizes, ThreadKind, ToolTime, ToolTotals, Totals,
    UsageReport, Weekday,
};

use super::{
    facts::{batch, main_thread},
    overview::{in_hours, minutes, of_threads, of_type, sunday, weekend},
    work::*,
};

/// Cost, sessions and active minutes.
fn numbers(report: &UsageReport) -> Vec<(Group, Cost, u64, u64)> {
    let rows = report.rows.iter();
    rows.map(|row| {
        let Totals {
            usage,
            sessions,
            active_ms,
        } = row.totals;
        (row.group.clone(), usage.cost, sessions, active_ms / 60_000)
    })
    .collect()
}

fn partly_priced(nanodollars: u64, unpriced_tokens: u64) -> Cost {
    Cost {
        nanodollars: Some(nanodollars),
        unpriced_tokens,
    }
}

#[test]
fn by_day_includes_the_days_without_any_use() {
    let (_fixture, replica) = copy_of(weekend());
    let filter = Filter::new(LONDON, dates("2026-10-21", "2026-10-26"));
    let report = report(&replica, filter, Dimension::Day);

    let day = |day| Group::Day(date(day));
    assert_eq!(
        numbers(&report),
        [
            (day("2026-10-21"), Cost::ZERO, 0, 0),
            (day("2026-10-22"), Cost::ZERO, 0, 0),
            (day("2026-10-23"), priced(1), 1, 0),
            (day("2026-10-24"), priced(460), 1, 10),
            (day("2026-10-25"), partly_priced(1_515, 10), 3, 36),
            (day("2026-10-26"), Cost::ZERO, 1, 0),
        ]
    );
    // Session 1 was in use on two days.
    assert_eq!(report.total.sessions, 5);
    assert_eq!(report.total.usage.cost, partly_priced(1_976, 10));
    assert_eq!(report.total.active_ms, minutes(46));
}

#[test]
fn a_report_covers_only_the_chosen_hours_and_threads() {
    let (_fixture, replica) = copy_of(weekend());
    let weekend = || Filter::new(LONDON, dates("2026-10-24", "2026-10-26"));

    let by_day = report(&replica, in_hours(&[], &[23, 0], weekend()), Dimension::Day);
    let day = |day| Group::Day(date(day));
    assert_eq!(
        numbers(&by_day),
        [
            (day("2026-10-24"), priced(460), 1, 10),
            (day("2026-10-25"), priced(1_310), 2, 26),
            (day("2026-10-26"), Cost::ZERO, 0, 0),
        ]
    );
    assert_eq!((by_day.total.sessions, by_day.total.active_ms), (2, minutes(36)));

    let subagent = |name: &str| Group::SubagentType(Some(name.to_owned()));
    let at_midnight = in_hours(&[Weekday::Sunday], &[0], weekend());
    let by_subagent = report(&replica, at_midnight.clone(), Dimension::Subagent);
    assert_eq!(
        numbers(&by_subagent),
        [
            (Group::MainThread, priced(1_160), 2, 20),
            (subagent("explorer"), priced(90), 1, 7),
            (subagent("reviewer"), priced(60), 1, 8),
        ]
    );
    let of_reviewer = of_threads(&[of_type("reviewer")], at_midnight);
    let by_subagent = report(&replica, of_reviewer, Dimension::Subagent);
    assert_eq!(numbers(&by_subagent), [(subagent("reviewer"), priced(60), 1, 8)]);

    // The only call began at half past one.
    let calls = |hour| tool_report(&replica, in_hours(&[], &[hour], weekend())).total.calls;
    assert_eq!([0, 1, 2].map(calls), [0, 1, 0]);
}

#[test]
fn by_project_counts_overlapping_sessions_of_one_project_once() {
    let (_fixture, replica) = copy_of(weekend());
    let filter = Filter::new(LONDON, dates("2026-10-25", "2026-10-26"));
    assert_eq!(
        numbers(&report(&replica, filter, Dimension::Project)),
        [
            (Group::Project(Some(project("shop"))), partly_priced(1_510, 10), 2, 33),
            (Group::Project(Some(project("site"))), priced(5), 1, 3),
            (Group::Project(None), Cost::ZERO, 1, 0),
        ]
    );
}

#[test]
fn by_branch_keeps_projects_apart() {
    let (_fixture, replica) = copy_of(weekend());
    let branch = |project_name: &str, name: Option<&str>| Group::Branch {
        project: Some(project(project_name)),
        branch: name.map(str::to_owned),
    };
    assert_eq!(
        numbers(&report(&replica, sunday(), Dimension::Branch)),
        [
            // 23:00 to 23:15, of which the last 5 minutes are the other session's, and 00:45 to 00:46
            (branch("shop", Some("main")), priced(1_200), 2, 16),
            // 23:10 to 23:25, 23:30 to 23:31 and 00:30 to 00:36
            (branch("shop", Some("till")), partly_priced(310, 10), 1, 22),
            (branch("site", None), priced(5), 1, 3),
        ]
    );
}

#[test]
fn by_model_divides_active_time_between_messages() {
    let (_fixture, replica) = copy_of(weekend());
    let model = |name: &str| Group::Model(Some(name.to_owned()));
    assert_eq!(
        numbers(&report(&replica, sunday(), Dimension::Model)),
        [
            // 23:00 to 23:25, 23:30 to 23:31, 00:45 to 00:46 and 01:30 to 01:33
            (model("model-a"), priced(1_395), 3, 30),
            (model("model-b"), priced(120), 1, 10),
            (
                model("model-c"),
                Cost {
                    nanodollars: None,
                    unpriced_tokens: 10
                },
                1,
                6
            ),
        ]
    );

    let only_one = Filter {
        models: vec![Some("model-b".to_owned())],
        ..sunday()
    };
    // The message to both models has a call to model-a too, which was filtered out.
    assert_eq!(
        numbers(&report(&replica, only_one, Dimension::Model)),
        [(model("model-b"), priced(120), 1, 10)]
    );
}

#[test]
fn by_subagent_counts_the_main_threads_separately() {
    let (_fixture, replica) = copy_of(weekend());
    let subagent = |name: &str| Group::SubagentType(Some(name.to_owned()));
    assert_eq!(
        numbers(&report(&replica, sunday(), Dimension::Subagent)),
        [
            // 23:00 to 23:20, 00:30 to 00:36, 00:45 to 00:46 and 01:30 to 01:33
            (Group::MainThread, partly_priced(1_365, 10), 3, 30),
            // 23:18 to 23:25
            (subagent("explorer"), priced(90), 1, 7),
            // 23:15 to 23:22 and 23:30 to 23:31
            (subagent("reviewer"), priced(60), 1, 8),
        ]
    );
}

#[test]
fn by_skill_follows_each_message() {
    let with_skill = |skill: Option<&str>, message| lustrum_model::Message {
        skill: skill.map(str::to_owned),
        ..message
    };
    let one = || main_thread("session-1");
    let (_fixture, replica) = copy_of([Batch {
        turn_spans: vec![span("session-1", "turn-1", "2026-10-25T12:30Z", 30)],
        messages: vec![
            in_turn(
                "turn-1",
                said(
                    "plain",
                    one(),
                    "2026-10-25T12:01Z",
                    "2026-10-25T12:02Z",
                    vec![call("model-a", 1, 0)],
                ),
            ),
            in_turn(
                "turn-1",
                with_skill(
                    Some("review"),
                    said(
                        "skilled",
                        one(),
                        "2026-10-25T12:10Z",
                        "2026-10-25T12:11Z",
                        vec![call("model-a", 9, 0)],
                    ),
                ),
            ),
        ],
        ..batch("item-1")
    }]);
    assert_eq!(
        numbers(&report(&replica, sunday(), Dimension::Skill)),
        [
            (Group::Skill(Some("review".to_owned())), priced(9), 1, 20),
            (Group::Skill(None), priced(1), 1, 10),
        ]
    );
}

#[test]
fn work_without_a_message_in_the_period_still_has_a_row() {
    let (_fixture, replica) = copy_of([Batch {
        sessions: vec![session("session-1", Some("shop"))],
        turn_spans: vec![span("session-1", "turn-1", "2026-10-25T00:10Z", 80)],
        messages: vec![in_turn(
            "turn-1",
            said(
                "message-1",
                main_thread("session-1"),
                "2026-10-24T22:55Z",
                "2026-10-24T22:56Z",
                vec![call("model-a", 1, 0)],
            ),
        )],
        ..batch("item-1")
    }]);
    let expected = Totals {
        active_ms: minutes(70),
        ..Totals::ZERO
    };
    let report = report(&replica, sunday(), Dimension::Project);
    assert_eq!(report.total, expected);
    assert_eq!(report.rows.len(), 1);
    assert_eq!(report.rows[0].totals, expected);
}

/// Four finished runs of `Shell` that take 1, 2, 3 and 10 minutes, one of them a failure, then one denied call and one
/// that never finished. `Read` runs twice.
fn tools() -> Batch {
    let calls = [
        ("shell-1", "Shell", "2026-10-25T10:00Z"),
        // Its exact start is a minute later.
        ("shell-2", "Shell", "2026-10-25T10:10Z"),
        ("shell-3", "Shell", "2026-10-25T10:20Z"),
        ("shell-4", "Shell", "2026-10-25T10:30Z"),
        ("shell-denied", "Shell", "2026-10-25T10:50Z"),
        ("shell-unfinished", "Shell", "2026-10-25T11:50Z"),
        ("read-1", "Read", "2026-10-25T12:00Z"),
        ("read-2", "Read", "2026-10-25T12:01Z"),
        ("read-monday", "Read", "2026-10-26T00:00Z"),
    ];
    let mut message = said(
        "message-1",
        main_thread("session-1"),
        "2026-10-25T10:00Z",
        "2026-10-26T00:00Z",
        vec![call("model-a", 1, 0)],
    );
    message.tool_calls = calls
        .map(|(id, tool, called_at)| tool_call(id, tool, called_at))
        .to_vec();
    Batch {
        sessions: vec![session("session-1", Some("shop"))],
        messages: vec![message],
        tool_starts: vec![exact_start("shell-2", "2026-10-25T10:11Z")],
        tool_results: vec![
            result("shell-1", "2026-10-25T10:10Z", Outcome::Succeeded, Some(500)),
            result("shell-2", "2026-10-25T10:13Z", Outcome::Failed, Some(40)),
            result("shell-3", "2026-10-25T10:21Z", Outcome::Succeeded, None),
            result("shell-4", "2026-10-25T10:33Z", Outcome::Succeeded, Some(60)),
            result("shell-denied", "2026-10-25T11:50Z", Outcome::Denied, Some(9_999)),
            result("read-1", "2026-10-25T12:00Z", Outcome::Succeeded, Some(0)),
            result("read-2", "2026-10-25T12:03Z", Outcome::Succeeded, None),
            result("read-monday", "2026-10-26T00:09Z", Outcome::Failed, Some(7)),
        ],
        ..batch("item-1")
    }
}

#[test]
fn by_tool_leaves_denied_and_unfinished_calls_out_of_the_times() {
    let (_fixture, replica) = copy_of([tools()]);
    let report = tool_report(&replica, sunday());

    let shell = ToolTotals {
        calls: 6,
        succeeded: 3,
        failed: 1,
        denied: 1,
        time: Some(ToolTime {
            total_ms: minutes(10 + 2 + 1 + 3),
            // Of 1, 2, 3 and 10
            p50_ms: minutes(2),
            p95_ms: minutes(10),
            exactly_timed_calls: 1,
            exact_p50_ms: Some(minutes(2)),
            exact_p95_ms: Some(minutes(2)),
        }),
        results: Some(ResultSizes {
            total_bytes: 600,
            largest_bytes: 500,
        }),
    };
    let read = ToolTotals {
        calls: 2,
        succeeded: 2,
        failed: 0,
        denied: 0,
        time: Some(ToolTime {
            total_ms: minutes(2),
            p50_ms: 0,
            p95_ms: minutes(2),
            exactly_timed_calls: 0,
            exact_p50_ms: None,
            exact_p95_ms: None,
        }),
        results: Some(ResultSizes {
            total_bytes: 0,
            largest_bytes: 0,
        }),
    };
    let rows: Vec<_> = report
        .rows
        .iter()
        .map(|row| (row.tool.name.as_str(), row.totals))
        .collect();
    assert_eq!(rows, [("Shell", shell), ("Read", read)]);
    assert_eq!(shell.unfinished(), 1);
    assert_eq!(shell.failure_rate(), Some(0.25));

    assert_eq!(
        report.total,
        ToolTotals {
            calls: 8,
            succeeded: 5,
            failed: 1,
            denied: 1,
            time: Some(ToolTime {
                total_ms: minutes(18),
                // Of 0, 1, 2, 2, 3 and 10
                p50_ms: minutes(2),
                p95_ms: minutes(10),
                exactly_timed_calls: 1,
                exact_p50_ms: Some(minutes(2)),
                exact_p95_ms: Some(minutes(2)),
            }),
            results: Some(ResultSizes {
                total_bytes: 600,
                largest_bytes: 500,
            }),
        }
    );
}

#[test]
fn exactly_timed_calls_have_percentiles_of_their_own() {
    let mut batch = tools();
    batch.tool_starts = vec![
        exact_start("shell-1", "2026-10-25T10:00Z"),
        exact_start("shell-3", "2026-10-25T10:20Z"),
        exact_start("shell-denied", "2026-10-25T11:00Z"),
    ];
    let (_fixture, replica) = copy_of([batch]);

    let time = tool_report(&replica, sunday()).rows[0].totals.time.unwrap();

    assert_eq!((time.p50_ms, time.p95_ms), (minutes(3), minutes(10)));
    // Those of 10 minutes and 1. The denied call never ran.
    assert_eq!(time.exactly_timed_calls, 2);
    assert_eq!(
        (time.exact_p50_ms, time.exact_p95_ms),
        (Some(minutes(1)), Some(minutes(10)))
    );
}

#[test]
fn a_tool_that_never_ran_has_no_times() {
    let mut batch = tools();
    batch.tool_results.retain(|result| result.tool_call == "shell-denied");
    let (_fixture, replica) = copy_of([batch]);
    let report = tool_report(&replica, sunday());
    assert_eq!(report.total.calls, 8);
    assert_eq!((report.total.time, report.total.results), (None, None));
    assert_eq!(report.total.failure_rate(), None);
}

#[test]
fn tool_filters_follow_the_message() {
    let (_fixture, replica) = copy_of([tools()]);
    let calls = |change: fn(&mut Filter)| {
        let mut filter = sunday();
        change(&mut filter);
        tool_report(&replica, filter).total.calls
    };
    assert_eq!(calls(|filter| filter.models = vec![Some("model-a".to_owned())]), 8);
    assert_eq!(calls(|filter| filter.models = vec![Some("model-b".to_owned())]), 0);
    assert_eq!(calls(|filter| filter.branches = vec![None]), 8);
    assert_eq!(calls(|filter| filter.branches = vec![Some("main".to_owned())]), 0);
}

#[test]
fn a_database_without_data_has_empty_reports() {
    let (_fixture, replica) = copy_of([]);
    for all_time in [true, false] {
        let filter = Filter::new(
            LONDON,
            if all_time {
                DateRange::default()
            } else {
                dates("2026-10-25", "2026-10-26")
            },
        );
        let tools = tool_report(&replica, filter.clone());
        assert_eq!(
            (tools.period.is_none(), tools.total, tools.rows.len()),
            (all_time, ToolTotals::ZERO, 0)
        );
        let by_project = report(&replica, filter.clone(), Dimension::Project);
        assert_eq!((by_project.total, by_project.rows.len()), (Totals::ZERO, 0));
        let by_day = report(&replica, filter, Dimension::Day);
        assert_eq!(by_day.rows.len(), if all_time { 0 } else { 2 });
    }
}

#[test]
fn requests_and_results_survive_being_sent_as_json() {
    let (fixture, replica) = copy_of(weekend());
    let filter = Filter {
        branches: vec![None, Some("main".to_owned())],
        weekdays: vec![Weekday::Sunday],
        hours: vec![hour(0), hour(1)],
        threads: vec![
            ThreadKind::MainThread,
            ThreadKind::SubagentType(None),
            of_type("reviewer"),
        ],
        ..Filter::new(LONDON, dates("2026-10-25", "2026-10-26"))
    };
    let json = serde_json::to_string(&filter).unwrap();
    assert_eq!(serde_json::from_str::<Filter>(&json).unwrap(), filter);
    let least: Filter = serde_json::from_str(r#"{"time_zone":"UTC"}"#).unwrap();
    assert_eq!(least, Filter::new("UTC", DateRange::default()));

    let overview = overview(&replica, filter.clone());
    let json = serde_json::to_string(&overview).unwrap();
    assert_eq!(
        serde_json::from_str::<lustrum_model::Overview>(&json).unwrap(),
        overview
    );

    for by in [
        Dimension::Day,
        Dimension::Branch,
        Dimension::Model,
        Dimension::Subagent,
        Dimension::Tool,
    ] {
        let filter = filter.clone();
        let report = replica.report(&lustrum_model::ReportRequest { filter, by }).unwrap();
        let json = serde_json::to_string(&report).unwrap();
        assert_eq!(serde_json::from_str::<lustrum_model::Report>(&json).unwrap(), report);
    }

    let page = sessions(&replica, filter.clone());
    let json = serde_json::to_string(&page).unwrap();
    assert_eq!(serde_json::from_str::<lustrum_model::SessionPage>(&json).unwrap(), page);
    let shell = super::work::tools(&replica, filter.clone(), Some("Shell"));
    let json = serde_json::to_string(&shell).unwrap();
    assert_eq!(serde_json::from_str::<lustrum_model::Tools>(&json).unwrap(), shell);
    let efficiency = efficiency(&fixture, &replica, filter);
    let json = serde_json::to_string(&efficiency).unwrap();
    assert_eq!(
        serde_json::from_str::<lustrum_model::Efficiency>(&json).unwrap(),
        efficiency
    );
}
