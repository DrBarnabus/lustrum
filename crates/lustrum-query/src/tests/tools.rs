//! Every expected number here is worked out by hand from the calls described.

use lustrum_model::{
    Batch, BucketSize, DateRange, DescriptorRow, Filter, Message, Outcome, ResultSizes, SelectedTool, SessionKey,
    SlowCall, ThreadId, ThreadKind, ToolBucket, ToolCall, ToolDetail, ToolKind, ToolTime, ToolTotals, ToolsRequest,
    Weekday,
};

use super::{
    facts::{AGENT, SOURCES, batch, main_thread},
    overview::{in_hours, minutes, of_threads, of_type, project_key, sunday},
    work::*,
};
use crate::{
    Replica,
    analytics::{MOST_DESCRIPTORS, MOST_SLOW_CALLS},
};

fn shell(id: &str, descriptor: Option<&str>, called_at: &str) -> ToolCall {
    ToolCall {
        descriptor: descriptor.map(str::to_owned),
        ..tool_call(id, "Shell", called_at)
    }
}

fn with_calls(message: Message, tool_calls: Vec<ToolCall>) -> Message {
    Message { tool_calls, ..message }
}

fn calls() -> [Batch; 2] {
    let build = Some("cargo build");
    let mut question = tool_call("question", "Ask", "2026-10-25T13:00Z");
    question.tool.kind = ToolKind::Question;
    let home = Batch {
        sessions: vec![session("session-1", Some("shop"))],
        threads: vec![subagent(agent("session-1", "agent-1"), Some("reviewer"))],
        messages: vec![
            with_calls(
                on_branch(
                    "main",
                    said(
                        "message-1",
                        main_thread("session-1"),
                        "2026-10-23T12:00Z",
                        "2026-10-26T09:00Z",
                        vec![call("model-a", 1, 0)],
                    ),
                ),
                vec![
                    shell("friday", build, "2026-10-23T12:00Z"),
                    shell("exact", build, "2026-10-25T10:00Z"),
                    shell("failed", build, "2026-10-25T10:10Z"),
                    shell("denied", Some("git push"), "2026-10-25T11:30Z"),
                    shell("unfinished", build, "2026-10-25T12:00Z"),
                    question,
                    shell("monday", None, "2026-10-26T09:00Z"),
                ],
            ),
            with_calls(
                on_branch(
                    "till",
                    said(
                        "message-2",
                        agent("session-1", "agent-1"),
                        "2026-10-25T11:00Z",
                        "2026-10-25T11:00Z",
                        vec![call("model-b", 1, 0)],
                    ),
                ),
                vec![shell("of-agent", Some("git status"), "2026-10-25T11:00Z")],
            ),
        ],
        tool_starts: vec![exact_start("exact", "2026-10-25T10:01Z")],
        tool_results: vec![
            // Long after midnight, but it belongs to Friday.
            result("friday", "2026-10-25T12:00Z", Outcome::Succeeded, Some(1)),
            result("exact", "2026-10-25T10:05Z", Outcome::Succeeded, Some(100)),
            result("failed", "2026-10-25T10:12Z", Outcome::Failed, Some(50)),
            result("denied", "2026-10-25T11:50Z", Outcome::Denied, Some(9_999)),
            result("question", "2026-10-25T13:50Z", Outcome::Succeeded, Some(5)),
            result("monday", "2026-10-26T09:01Z", Outcome::Succeeded, Some(7)),
            result("of-agent", "2026-10-25T11:09Z", Outcome::Succeeded, None),
        ],
        ..batch("home-1")
    };
    let work = Batch {
        sessions: vec![session("session-2", Some("site"))],
        messages: vec![with_calls(
            said(
                "message-3",
                main_thread("session-2"),
                "2026-10-26T10:00Z",
                "2026-10-26T10:00Z",
                vec![call("model-a", 1, 0)],
            ),
            vec![shell("elsewhere", build, "2026-10-26T10:00Z")],
        )],
        tool_results: vec![result("elsewhere", "2026-10-26T10:03Z", Outcome::Succeeded, None)],
        ..from_second_source("work-1")
    };
    [home, work]
}

fn weekend() -> Filter {
    Filter::new(LONDON, dates("2026-10-24", "2026-10-26"))
}

fn detail(replica: &Replica, filter: Filter, tool: &str) -> ToolDetail {
    tools(replica, filter, Some(tool)).selected.unwrap()
}

pub fn detail_of_descriptor(replica: &Replica, filter: Filter, tool: &str, descriptor: &str) -> ToolDetail {
    let selected = Some(SelectedTool {
        name: tool.to_owned(),
        descriptor: Some(descriptor.to_owned()),
    });
    replica
        .tools(&ToolsRequest { filter, selected })
        .unwrap()
        .selected
        .unwrap()
}

fn time(total: i64, p50: i64, p95: i64) -> Option<ToolTime> {
    Some(ToolTime {
        total_ms: minutes(total),
        p50_ms: minutes(p50),
        p95_ms: minutes(p95),
        exactly_timed_calls: 0,
        exact_p50_ms: None,
        exact_p95_ms: None,
    })
}

fn timed_exactly_once(time: Option<ToolTime>, exact: i64) -> Option<ToolTime> {
    time.map(|time| ToolTime {
        exactly_timed_calls: 1,
        exact_p50_ms: Some(minutes(exact)),
        exact_p95_ms: Some(minutes(exact)),
        ..time
    })
}

fn bytes(total_bytes: u64, largest_bytes: u64) -> Option<ResultSizes> {
    Some(ResultSizes {
        total_bytes,
        largest_bytes,
    })
}

#[test]
fn a_call_counts_in_the_hour_and_thread_that_it_started_in() {
    let (_fixture, replica) = copy_of(calls());
    let all_time = || Filter::new(LONDON, DateRange::default());
    let shell_calls = |filter: Filter| {
        let totals = detail(&replica, filter, "Shell").totals;
        (totals.calls, totals.succeeded, totals.failed, totals.denied)
    };
    // Its message began two days earlier, at another hour.
    assert_eq!(shell_calls(in_hours(&[], &[10], sunday())), (2, 1, 1, 0));
    let at_ten = detail(&replica, in_hours(&[], &[10], sunday()), "Shell");
    assert_eq!(at_ten.by_descriptor.len(), 1);
    let slowest: Vec<_> = at_ten.slowest.iter().map(|call| call.id.as_str()).collect();
    assert_eq!(slowest, ["exact", "failed"]);
    // At noon in UTC on Friday, when the clocks were an hour ahead
    assert_eq!(
        shell_calls(in_hours(&[Weekday::Friday], &[13], all_time())),
        (1, 1, 0, 0)
    );
    let at_one = tools(&replica, in_hours(&[], &[13], all_time()), None).report;
    assert_eq!((at_one.total.calls, at_one.rows.len()), (2, 2));
    // What model called it doesn't depend on the hour of its message.
    let of_model = Filter {
        models: vec![Some("model-a".to_owned())],
        ..in_hours(&[], &[10], sunday())
    };
    assert_eq!(shell_calls(of_model), (2, 1, 1, 0));

    assert_eq!(shell_calls(of_threads(&[of_type("reviewer")], sunday())), (1, 1, 0, 0));
    assert_eq!(
        shell_calls(of_threads(&[ThreadKind::MainThread], sunday())),
        (4, 1, 1, 1)
    );
    assert_eq!(
        shell_calls(of_threads(&[ThreadKind::SubagentType(None)], sunday())).0,
        0
    );
}

#[test]
fn a_selected_tool_is_divided_by_descriptor() {
    let (_fixture, replica) = copy_of(calls());
    let detail = detail(&replica, weekend(), "Shell");

    let once = ToolTotals {
        calls: 1,
        ..ToolTotals::ZERO
    };
    let expected = [
        (
            Some("cargo build"),
            ToolTotals {
                calls: 4,
                succeeded: 2,
                failed: 1,
                denied: 0,
                // 2, 3 and 4
                time: timed_exactly_once(time(9, 3, 4), 4),
                results: bytes(150, 100),
            },
        ),
        (Some("git push"), ToolTotals { denied: 1, ..once }),
        (
            Some("git status"),
            ToolTotals {
                succeeded: 1,
                time: time(9, 9, 9),
                ..once
            },
        ),
        (
            None,
            ToolTotals {
                succeeded: 1,
                time: time(1, 1, 1),
                results: bytes(7, 7),
                ..once
            },
        ),
    ];
    let expected = expected.map(|(descriptor, totals)| DescriptorRow {
        descriptor: descriptor.map(str::to_owned),
        totals,
    });
    assert_eq!(detail.descriptors, 4);
    assert_eq!(detail.by_descriptor, expected);
    assert_eq!(
        detail.totals,
        ToolTotals {
            calls: 7,
            succeeded: 4,
            failed: 1,
            denied: 1,
            // 1, 2, 3, 4 and 9
            time: timed_exactly_once(time(19, 3, 9), 4),
            results: bytes(157, 100),
        }
    );
}

#[test]
fn a_selected_descriptor_has_a_trend_and_slowest_calls_of_its_own() {
    let (_fixture, replica) = copy_of(calls());
    let whole = detail(&replica, weekend(), "Shell");
    let build = detail_of_descriptor(&replica, weekend(), "Shell", "cargo build");

    assert_eq!(
        (build.descriptors, &build.by_descriptor),
        (whole.descriptors, &whole.by_descriptor)
    );
    assert_eq!(build.totals, whole.by_descriptor[0].totals);
    let sunday = ToolTotals {
        calls: 3,
        succeeded: 1,
        failed: 1,
        denied: 0,
        // 2 and 4
        time: timed_exactly_once(time(6, 2, 4), 4),
        results: bytes(150, 100),
    };
    let monday = ToolTotals {
        calls: 1,
        succeeded: 1,
        failed: 0,
        denied: 0,
        time: time(3, 3, 3),
        results: None,
    };
    let trend: Vec<_> = build.over_time.buckets.iter().map(|bucket| bucket.totals).collect();
    assert_eq!(trend, [ToolTotals::ZERO, sunday, monday]);
    let slowest: Vec<_> = build.slowest.iter().map(|call| call.id.as_str()).collect();
    assert_eq!(slowest, ["exact", "elsewhere", "failed"]);

    let on_till = Filter {
        branches: vec![Some("till".to_owned())],
        ..weekend()
    };
    assert_eq!(
        detail_of_descriptor(&replica, on_till, "Shell", "cargo build").totals,
        ToolTotals::ZERO
    );
}

#[test]
fn a_descriptor_without_calls_of_the_tool_leaves_the_rest_of_the_detail() {
    let (_fixture, replica) = copy_of(calls());
    // The question has none, and no call at all has the other.
    for (tool, descriptor, descriptors) in [("Ask", "cargo build", 1), ("Shell", "never", 4)] {
        let detail = detail_of_descriptor(&replica, weekend(), tool, descriptor);
        assert_eq!((detail.totals, detail.slowest), (ToolTotals::ZERO, vec![]));
        let mut trend = detail.over_time.buckets.iter();
        assert!(trend.len() == 3 && trend.all(|bucket| bucket.totals == ToolTotals::ZERO));
        assert_eq!(detail.descriptors, descriptors);
    }
}

#[test]
fn a_selected_tool_has_a_trend_with_the_days_without_calls() {
    let (_fixture, replica) = copy_of(calls());
    let trend = detail(&replica, weekend(), "Shell").over_time;

    let sunday = ToolTotals {
        calls: 5,
        succeeded: 2,
        failed: 1,
        denied: 1,
        // 2, 4 and 9
        time: timed_exactly_once(time(15, 4, 9), 4),
        results: bytes(150, 100),
    };
    let monday = ToolTotals {
        calls: 2,
        succeeded: 2,
        failed: 0,
        denied: 0,
        time: time(4, 1, 3),
        results: bytes(7, 7),
    };
    assert_eq!(trend.bucket_size, BucketSize::Day);
    let bucket = |starts_at, totals| ToolBucket {
        starts_at: at(starts_at),
        totals,
    };
    assert_eq!(
        trend.buckets,
        [
            bucket("2026-10-23T23:00Z", ToolTotals::ZERO),
            bucket("2026-10-24T23:00Z", sunday),
            bucket("2026-10-26T00:00Z", monday),
        ]
    );
}

#[test]
fn a_slow_call_says_which_one_it_is() {
    let (_fixture, replica) = copy_of(calls());
    let slow_call = |id: &str, descriptor: Option<&str>, started_at, elapsed| SlowCall {
        session: SessionKey {
            agent_type: AGENT.to_owned(),
            id: "session-1".to_owned(),
        },
        thread: ThreadId::Main,
        id: id.to_owned(),
        descriptor: descriptor.map(str::to_owned),
        started_at: at(started_at),
        elapsed_ms: minutes(elapsed),
        has_exact_start: false,
    };
    let build = Some("cargo build");
    let elsewhere = slow_call("elsewhere", build, "2026-10-26T10:00Z", 3);
    assert_eq!(
        detail(&replica, weekend(), "Shell").slowest,
        [
            SlowCall {
                thread: ThreadId::Subagent("agent-1".to_owned()),
                ..slow_call("of-agent", Some("git status"), "2026-10-25T11:00Z", 9)
            },
            SlowCall {
                has_exact_start: true,
                ..slow_call("exact", build, "2026-10-25T10:01Z", 4)
            },
            SlowCall {
                session: SessionKey {
                    id: "session-2".to_owned(),
                    ..elsewhere.session.clone()
                },
                ..elsewhere
            },
            slow_call("failed", build, "2026-10-25T10:10Z", 2),
            slow_call("monday", None, "2026-10-26T09:00Z", 1),
        ]
    );
}

#[test]
fn a_tool_that_waits_for_a_person_has_no_slowest_calls() {
    let (_fixture, replica) = copy_of(calls());
    let detail = detail(&replica, weekend(), "Ask");
    assert_eq!(detail.by_descriptor[0].totals.time, time(50, 50, 50));
    assert_eq!(detail.slowest, []);
}

#[test]
fn a_selected_tool_follows_the_filter() {
    let (_fixture, replica) = copy_of(calls());
    let slowest = |change: fn(&mut Filter)| {
        let mut filter = weekend();
        change(&mut filter);
        let detail = detail(&replica, filter, "Shell");
        let calls = |totals: &ToolTotals| totals.calls;
        let by_descriptor: u64 = detail.by_descriptor.iter().map(|row| calls(&row.totals)).sum();
        let over_time: u64 = detail
            .over_time
            .buckets
            .iter()
            .map(|bucket| calls(&bucket.totals))
            .sum();
        assert_eq!(by_descriptor, over_time);
        let slowest = detail.slowest.into_iter().map(|call| call.id);
        (over_time, slowest.collect::<Vec<_>>().join(" "))
    };
    let of_first_message = (5, "exact failed monday".to_owned());
    let of_agent = (1, "of-agent".to_owned());
    let elsewhere = (1, "elsewhere".to_owned());

    assert_eq!(slowest(|filter| filter.projects = vec![project_key("site")]), elsewhere);
    assert_eq!(
        slowest(|filter| filter.sources = vec![SOURCES[1].to_owned()]),
        elsewhere
    );
    assert_eq!(
        slowest(|filter| filter.models = vec![Some("model-b".to_owned())]),
        of_agent
    );
    assert_eq!(
        slowest(|filter| filter.branches = vec![Some("main".to_owned())]),
        of_first_message
    );
    assert_eq!(slowest(|filter| filter.branches = vec![None]), elsewhere);
}

#[test]
fn the_report_is_the_one_by_tool() {
    let (_fixture, replica) = copy_of(calls());
    for filter in [weekend(), sunday(), Filter::new(LONDON, DateRange::default())] {
        let tools = tools(&replica, filter.clone(), None);
        assert_eq!(tools.report, tool_report(&replica, filter));
        assert_eq!(tools.selected, None);
    }
}

#[test]
fn only_the_most_called_descriptors_and_the_slowest_calls_have_a_row() {
    let descriptor = |number: usize| format!("program-{number:03}");
    let many = MOST_DESCRIPTORS + 5;
    let mut message = said(
        "message-1",
        main_thread("session-1"),
        "2026-10-25T10:00Z",
        "2026-10-25T10:00Z",
        Vec::new(),
    );
    let mut results = Vec::new();
    for number in 0..many {
        let mut called = shell(
            &format!("call-{number}"),
            Some(&descriptor(number)),
            "2026-10-25T10:00Z",
        );
        called.called_at += number as i64;
        let mut finished = result(&called.id, "2026-10-25T10:01Z", Outcome::Succeeded, None);
        finished.ended_at += number as i64;
        results.push(finished);
        message.tool_calls.push(called);
    }
    let again = shell("again", Some(&descriptor(many - 1)), "2026-10-25T11:00Z");
    message.tool_calls.push(again);
    let (_fixture, replica) = copy_of([Batch {
        messages: vec![message],
        tool_results: results,
        ..batch("item-1")
    }]);

    let detail = detail(&replica, sunday(), "Shell");
    assert_eq!(detail.descriptors, many as u64);
    let rows = detail.by_descriptor.into_iter();
    let descriptors: Vec<_> = rows.filter_map(|row| row.descriptor).collect();
    let expected: Vec<_> = [many - 1]
        .into_iter()
        .chain(0..MOST_DESCRIPTORS - 1)
        .map(descriptor)
        .collect();
    assert_eq!(descriptors, expected);
    // All took a minute, so the latest come first.
    let slowest: Vec<_> = detail.slowest.into_iter().map(|call| call.id).collect();
    let latest = (0..many).rev().take(MOST_SLOW_CALLS);
    assert_eq!(
        slowest,
        latest.map(|number| format!("call-{number}")).collect::<Vec<_>>()
    );

    let without_a_row = descriptor(many - 2);
    assert!(!descriptors.contains(&without_a_row));
    let detail = detail_of_descriptor(&replica, sunday(), "Shell", &without_a_row);
    assert_eq!((detail.totals.calls, detail.totals.time), (1, time(1, 1, 1)));
}

#[test]
fn a_tool_that_was_not_called_has_an_empty_detail() {
    let (_fixture, replica) = copy_of(calls());
    let (_other_fixture, empty) = copy_of([]);
    let all_time = Filter::new(LONDON, DateRange::default());
    let later = Filter::new(LONDON, dates("2026-11-01", "2026-11-03"));
    for (replica, filter, tool, buckets) in [
        (&replica, weekend(), "Never", 3),
        (&replica, later, "Shell", 3),
        (&empty, weekend(), "Shell", 3),
        (&empty, all_time, "Shell", 0),
    ] {
        let tools = tools(replica, filter, Some(tool));
        assert_eq!(tools.report.period.is_none(), buckets == 0);
        let detail = tools.selected.unwrap();
        assert_eq!(
            (detail.totals, detail.descriptors, detail.by_descriptor, detail.slowest),
            (ToolTotals::ZERO, 0, vec![], vec![])
        );
        let trend: Vec<_> = detail.over_time.buckets.iter().map(|bucket| bucket.totals).collect();
        assert_eq!(trend, vec![ToolTotals::ZERO; buckets]);
    }
}
