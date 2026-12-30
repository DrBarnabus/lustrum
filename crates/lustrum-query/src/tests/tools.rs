//! Every expected number here is worked out by hand from the calls described.

use lustrum_model::{
    Batch, BucketSize, CallList, DateRange, DescriptorChoice, DescriptorOrder, DescriptorRow, Filter, FirstOf,
    ListedCall, Message, NamedSession, NamedSubagent, Outcome, ResultSizes, Session, SessionKey, ThreadId, ThreadKind,
    ToolBucket, ToolCall, ToolDetail, ToolKind, ToolRequest, ToolResult, ToolTime, ToolTotals, Weekday,
};

use super::{
    facts::{AGENT, SOURCES, batch, main_thread},
    overview::{in_hours, minutes, of_threads, of_type, project_key, sunday},
    work::*,
};
use crate::Replica;

const MOST: usize = FirstOf::<()>::MOST;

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
        sessions: vec![Session {
            title: Some("Stock the shop".to_owned()),
            ..session("session-1", Some("shop"))
        }],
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

fn chosen(replica: &Replica, filter: Filter, name: &str, descriptor: DescriptorChoice, calls: CallList) -> ToolDetail {
    let request = ToolRequest {
        descriptor,
        calls,
        ..tool_request(filter, name)
    };
    replica.tool(&request).unwrap()
}

pub fn detail_of_descriptor(replica: &Replica, filter: Filter, name: &str, descriptor: &str) -> ToolDetail {
    let descriptor = DescriptorChoice::Only(descriptor.to_owned());
    chosen(replica, filter, name, descriptor, CallList::Slowest)
}

fn ids(detail: &ToolDetail) -> Vec<&str> {
    detail.calls.first.iter().map(|call| call.id.as_str()).collect()
}

fn descriptors(detail: &ToolDetail) -> Vec<Option<&str>> {
    let rows = detail.descriptors.first.iter();
    rows.map(|row| row.descriptor.as_deref()).collect()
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
        let totals = tool(&replica, filter, "Shell").totals;
        (totals.calls, totals.succeeded, totals.failed, totals.denied)
    };
    // Its message began two days earlier, at another hour.
    assert_eq!(shell_calls(in_hours(&[], &[10], sunday())), (2, 1, 1, 0));
    let at_ten = tool(&replica, in_hours(&[], &[10], sunday()), "Shell");
    assert_eq!(at_ten.descriptors.total, 1);
    assert_eq!(ids(&at_ten), ["exact", "failed"]);
    // At noon in UTC on Friday, when the clocks were an hour ahead
    assert_eq!(
        shell_calls(in_hours(&[Weekday::Friday], &[13], all_time())),
        (1, 1, 0, 0)
    );
    let at_one = tool_report(&replica, in_hours(&[], &[13], all_time()));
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
    let detail = tool(&replica, weekend(), "Shell");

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
    assert_eq!(detail.descriptors.total, 4);
    assert_eq!(detail.descriptors.first, expected);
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
fn a_selected_descriptor_has_a_trend_and_calls_of_its_own() {
    let (_fixture, replica) = copy_of(calls());
    let whole = tool(&replica, weekend(), "Shell");
    let build = detail_of_descriptor(&replica, weekend(), "Shell", "cargo build");

    assert_eq!(build.descriptors, whole.descriptors);
    assert_eq!(build.totals, whole.descriptors.first[0].totals);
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
    assert_eq!(ids(&build), ["exact", "elsewhere", "failed"]);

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
fn the_calls_without_a_descriptor_can_be_chosen() {
    let (_fixture, replica) = copy_of(calls());
    let without = chosen(
        &replica,
        weekend(),
        "Shell",
        DescriptorChoice::Without,
        CallList::Slowest,
    );

    assert_eq!(
        without.totals,
        tool(&replica, weekend(), "Shell").descriptors.first[3].totals
    );
    assert_eq!(without.descriptors.total, 4);
    assert_eq!(ids(&without), ["monday"]);
    let buckets = without.over_time.buckets.iter();
    assert_eq!(buckets.map(|bucket| bucket.totals.calls).collect::<Vec<_>>(), [0, 0, 1]);
}

#[test]
fn a_descriptor_without_calls_of_the_tool_leaves_the_rest_of_the_detail() {
    let (_fixture, replica) = copy_of(calls());
    // The question has none, and no call at all has the other.
    for (name, descriptor, rows) in [("Ask", "cargo build", 1), ("Shell", "never", 4)] {
        let detail = detail_of_descriptor(&replica, weekend(), name, descriptor);
        assert_eq!((detail.totals, detail.calls.total), (ToolTotals::ZERO, 0));
        assert_eq!((detail.calls.first, detail.sessions), (vec![], vec![]));
        let mut trend = detail.over_time.buckets.iter();
        assert!(trend.len() == 3 && trend.all(|bucket| bucket.totals == ToolTotals::ZERO));
        assert_eq!(detail.descriptors.total, rows);
    }
}

#[test]
fn each_list_has_its_calls_and_as_many_as_the_totals_say() {
    let (_fixture, replica) = copy_of(calls());
    let listed = |list| {
        let detail = chosen(&replica, weekend(), "Shell", DescriptorChoice::Any, list);
        let calls: Vec<_> = detail
            .calls
            .first
            .iter()
            .map(|call| (call.id.clone(), call.outcome, call.elapsed_ms, call.result_bytes))
            .collect();
        (detail.calls.total, calls, detail.totals)
    };
    let call = |id: &str, outcome, elapsed: Option<i64>, bytes| (id.to_owned(), outcome, elapsed.map(minutes), bytes);
    let failed = || call("failed", Outcome::Failed, Some(2), Some(50));
    let succeeded = |id, elapsed, bytes| call(id, Outcome::Succeeded, Some(elapsed), bytes);

    let (total, calls, totals) = listed(CallList::Slowest);
    assert_eq!(total, totals.succeeded + totals.failed);
    assert_eq!(
        calls,
        [
            succeeded("of-agent", 9, None),
            succeeded("exact", 4, Some(100)),
            succeeded("elsewhere", 3, None),
            failed(),
            succeeded("monday", 1, Some(7)),
        ]
    );
    let (total, calls, totals) = listed(CallList::Failed);
    assert_eq!((total, calls), (totals.failed, vec![failed()]));
    // What was said about its denial is no result, and it never ran.
    let (total, calls, totals) = listed(CallList::Denied);
    assert_eq!(
        (total, calls),
        (totals.denied, vec![call("denied", Outcome::Denied, None, None)])
    );
    let (total, calls, totals) = listed(CallList::LargestResults);
    assert_eq!(
        (total, calls),
        (
            3,
            vec![
                succeeded("exact", 4, Some(100)),
                failed(),
                succeeded("monday", 1, Some(7)),
            ]
        )
    );
    assert_eq!(totals.results, bytes(157, 100));
}

#[test]
fn equal_calls_start_with_the_latest_and_then_go_by_their_id() {
    let at_ten = "2026-10-25T10:00Z";
    let later = "2026-10-25T10:01Z";
    let called = [
        ("e", at_ten),
        ("b", at_ten),
        ("f", later),
        ("d", at_ten),
        ("c", later),
        ("a", at_ten),
        ("slow", at_ten),
        ("unfinished", at_ten),
    ];
    let failed = |id, ended_at| result(id, ended_at, Outcome::Failed, Some(10));
    let denied = |id| result(id, later, Outcome::Denied, None);
    let message = said(
        "message-1",
        main_thread("session-1"),
        at_ten,
        later,
        vec![call("model-a", 1, 0)],
    );
    let called = called.map(|(id, called_at)| shell(id, None, called_at));
    let (_fixture, replica) = copy_of([Batch {
        messages: vec![with_calls(message, called.to_vec())],
        tool_starts: vec![exact_start("unfinished", at_ten)],
        tool_results: vec![
            failed("b", "2026-10-25T10:02Z"),
            failed("a", "2026-10-25T10:02Z"),
            failed("c", "2026-10-25T10:03Z"),
            result("slow", "2026-10-25T10:05Z", Outcome::Succeeded, None),
            denied("e"),
            denied("d"),
            denied("f"),
        ],
        ..batch("item-1")
    }]);
    let listed = |list| chosen(&replica, sunday(), "Shell", DescriptorChoice::Any, list);

    for (list, total, expected) in [
        (CallList::Slowest, 4, ["slow", "c", "a", "b"].as_slice()),
        (CallList::Failed, 3, &["c", "a", "b"]),
        (CallList::Denied, 3, &["f", "d", "e"]),
        (CallList::LargestResults, 3, &["c", "a", "b"]),
    ] {
        let detail = listed(list);
        assert_eq!(ids(&detail), expected, "{list:?}");
        assert_eq!(detail.calls.total, total, "{list:?}");
    }
    let detail = listed(CallList::Slowest);
    assert_eq!((detail.totals.calls, detail.totals.unfinished()), (8, 1));
    assert_eq!(detail.totals.time.unwrap().exactly_timed_calls, 0);
}

/// What became of a call and how many minutes it took, or `None` if it is unfinished.
type Ran = Option<(Outcome, i64)>;

#[test]
fn descriptors_are_in_the_order_asked_for() {
    use Outcome::{Denied, Failed, Succeeded};
    let few: [(Option<&str>, Ran); 15] = [
        (Some("a"), Some((Succeeded, 1))),
        (Some("a"), Some((Succeeded, 1))),
        (Some("a"), Some((Failed, 4))),
        (Some("b"), Some((Failed, 2))),
        (Some("b"), Some((Failed, 3))),
        (Some("d"), Some((Succeeded, 5))),
        (Some("d"), Some((Succeeded, 5))),
        (Some("c"), Some((Succeeded, 5))),
        (Some("c"), Some((Succeeded, 5))),
        (Some("e"), None),
        (Some("e"), None),
        (Some("e"), None),
        (Some("e"), None),
        (None, Some((Denied, 1))),
        (Some("f"), Some((Succeeded, 5))),
    ];
    // The longest one isn't the 95th percentile.
    let many = (0..20).map(|number| (Some("g"), Some((Succeeded, if number == 7 { 9 } else { 4 }))));
    let calls = few.into_iter().chain(many);
    let mut message = said(
        "message-1",
        main_thread("session-1"),
        "2026-10-25T10:00Z",
        "2026-10-25T10:00Z",
        vec![call("model-a", 1, 0)],
    );
    let mut results = Vec::new();
    for (number, (descriptor, ran)) in calls.enumerate() {
        let called = shell(&format!("call-{number}"), descriptor, "2026-10-25T10:00Z");
        if let Some((outcome, took)) = ran {
            let mut finished = result(&called.id, "2026-10-25T10:00Z", outcome, None);
            finished.ended_at += minutes(took) as i64;
            results.push(finished);
        }
        message.tool_calls.push(called);
    }
    let (_fixture, replica) = copy_of([Batch {
        messages: vec![message],
        tool_results: results,
        ..batch("item-1")
    }]);

    // `-` stands for the calls without one.
    for (order, expected) in [
        (DescriptorOrder::Calls, "geabcdf-"),
        (DescriptorOrder::FailureRate, "bagcdfe-"),
        (DescriptorOrder::P50, "cdfgbae-"),
        (DescriptorOrder::P95, "cdfgabe-"),
        (DescriptorOrder::TotalTime, "gcdabfe-"),
    ] {
        let request = ToolRequest {
            descriptors_by: order,
            ..tool_request(sunday(), "Shell")
        };
        let detail = replica.tool(&request).unwrap();
        let in_order: String = descriptors(&detail)
            .into_iter()
            .map(|descriptor| descriptor.unwrap_or("-"))
            .collect();
        assert_eq!(in_order, expected, "{order:?}");
    }
}

/// How long the calls took, in seconds, with those that were timed exactly.
fn seconds(total: u64, (p50, p95): (u64, u64), exact: (u64, u64, u64)) -> Option<ToolTime> {
    let (exactly_timed_calls, exact_p50, exact_p95) = exact;
    Some(ToolTime {
        total_ms: total * 1000,
        p50_ms: p50 * 1000,
        p95_ms: p95 * 1000,
        exactly_timed_calls,
        exact_p50_ms: Some(exact_p50 * 1000),
        exact_p95_ms: Some(exact_p95 * 1000),
    })
}

#[test]
fn the_95th_percentile_of_many_calls_is_not_the_longest() {
    let mut message = said(
        "message-1",
        main_thread("session-1"),
        "2026-10-25T10:00Z",
        "2026-10-26T10:00Z",
        vec![call("model-a", 1, 0)],
    );
    let (mut starts, mut results) = (Vec::new(), Vec::new());
    // One of each length from 1 second to 40, in no order.
    for took in (1..=40).map(|number| number * 17 % 41) {
        let id = format!("call-{took}");
        let descriptor = if took <= 24 { "cargo build" } else { "cargo test" };
        let called_at = if took <= 10 {
            "2026-10-26T10:00Z"
        } else {
            "2026-10-25T10:00Z"
        };
        let mut started = exact_start(&id, called_at);
        if (5..=25).contains(&took) {
            started.started_at += 1000;
            starts.push(started.clone());
        }
        results.push(ToolResult {
            ended_at: started.started_at + took * 1000,
            ..result(&id, called_at, Outcome::Succeeded, None)
        });
        message.tool_calls.push(shell(&id, Some(descriptor), called_at));
    }
    let (_fixture, replica) = copy_of([Batch {
        messages: vec![message],
        tool_starts: starts,
        tool_results: results,
        ..batch("item-1")
    }]);

    // Of 1 to 40, and 5 to 25
    let all = seconds(820, (20, 38), (21, 15, 24));
    // Of 1 to 24, and 5 to 24
    let of_build = seconds(300, (12, 23), (20, 14, 23));
    // Of 25 to 40, and 25
    let of_test = seconds(520, (32, 40), (1, 25, 25));
    // Of 11 to 40, and 11 to 25
    let on_sunday = seconds(765, (25, 39), (15, 18, 25));
    // Of 1 to 10, and 5 to 10
    let on_monday = seconds(55, (5, 10), (6, 7, 10));

    assert_eq!(tool_report(&replica, weekend()).rows[0].totals.time, all);
    let detail = tool(&replica, weekend(), "Shell");
    assert_eq!(detail.totals.time, all);
    assert_eq!(detail.calls.first[0].elapsed_ms, Some(40_000));
    let times: Vec<_> = detail.descriptors.first.iter().map(|row| row.totals.time).collect();
    assert_eq!(times, [of_build, of_test]);
    let times: Vec<_> = detail.over_time.buckets.iter().map(|day| day.totals.time).collect();
    assert_eq!(times, [None, on_sunday, on_monday]);

    let chosen = detail_of_descriptor(&replica, weekend(), "Shell", "cargo build");
    assert_eq!(chosen.totals.time, of_build);
}

#[test]
fn a_selected_tool_has_a_trend_with_the_days_without_calls() {
    let (_fixture, replica) = copy_of(calls());
    let trend = tool(&replica, weekend(), "Shell").over_time;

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
fn a_listed_call_says_which_one_it_is_and_of_which_session() {
    let (_fixture, replica) = copy_of(calls());
    let key = |id: &str| SessionKey {
        agent_type: AGENT.to_owned(),
        id: id.to_owned(),
    };
    let listed_call = |id: &str, descriptor: Option<&str>, started_at, elapsed, result_bytes| ListedCall {
        session: key("session-1"),
        thread: ThreadId::Main,
        id: id.to_owned(),
        descriptor: descriptor.map(str::to_owned),
        started_at: at(started_at),
        outcome: Outcome::Succeeded,
        elapsed_ms: Some(minutes(elapsed)),
        has_exact_start: false,
        result_bytes,
    };
    let build = Some("cargo build");
    let detail = tool(&replica, weekend(), "Shell");
    assert_eq!(
        detail.calls.first,
        [
            ListedCall {
                thread: ThreadId::Subagent("agent-1".to_owned()),
                ..listed_call("of-agent", Some("git status"), "2026-10-25T11:00Z", 9, None)
            },
            ListedCall {
                has_exact_start: true,
                ..listed_call("exact", build, "2026-10-25T10:01Z", 4, Some(100))
            },
            ListedCall {
                session: key("session-2"),
                ..listed_call("elsewhere", build, "2026-10-26T10:00Z", 3, None)
            },
            ListedCall {
                outcome: Outcome::Failed,
                ..listed_call("failed", build, "2026-10-25T10:10Z", 2, Some(50))
            },
            listed_call("monday", None, "2026-10-26T09:00Z", 1, Some(7)),
        ]
    );
    let shop = NamedSession {
        session: key("session-1"),
        title: Some("Stock the shop".to_owned()),
        project: Some(project("shop")),
        subagents: vec![NamedSubagent {
            id: "agent-1".to_owned(),
            subagent_type: Some("reviewer".to_owned()),
        }],
    };
    let site = NamedSession {
        session: key("session-2"),
        title: None,
        project: Some(project("site")),
        subagents: vec![],
    };
    assert_eq!(detail.sessions, [shop, site]);
}

#[test]
fn a_tool_that_waits_for_a_person_has_its_slowest_calls_too() {
    let (_fixture, replica) = copy_of(calls());
    let detail = tool(&replica, weekend(), "Ask");
    assert_eq!(detail.descriptors.first[0].totals.time, time(50, 50, 50));
    assert_eq!(ids(&detail), ["question"]);
}

#[test]
fn a_selected_tool_follows_the_filter() {
    let (_fixture, replica) = copy_of(calls());
    let slowest = |change: fn(&mut Filter)| {
        let mut filter = weekend();
        change(&mut filter);
        let detail = tool(&replica, filter, "Shell");
        let calls = |totals: &ToolTotals| totals.calls;
        let by_descriptor: u64 = detail.descriptors.first.iter().map(|row| calls(&row.totals)).sum();
        let over_time: u64 = detail
            .over_time
            .buckets
            .iter()
            .map(|bucket| calls(&bucket.totals))
            .sum();
        assert_eq!(by_descriptor, over_time);
        (over_time, ids(&detail).join(" "))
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
fn only_the_first_descriptors_and_calls_are_listed_with_how_many_there_are() {
    let descriptor = |number: usize| format!("program-{number:03}");
    let many = MOST + 5;
    let mut message = said(
        "message-1",
        main_thread("session-1"),
        "2026-10-25T10:00Z",
        "2026-10-25T10:00Z",
        vec![call("model-a", 1, 0)],
    );
    let mut results = Vec::new();
    for number in 0..many {
        let mut called = shell(
            &format!("call-{number}"),
            Some(&descriptor(number)),
            "2026-10-25T10:00Z",
        );
        called.called_at += number as i64;
        let mut finished = result(&called.id, "2026-10-25T10:01Z", Outcome::Failed, Some(1));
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

    let detail = tool(&replica, sunday(), "Shell");
    assert_eq!(detail.descriptors.total, many as u64);
    let expected: Vec<_> = [many - 1].into_iter().chain(0..MOST - 1).map(descriptor).collect();
    let listed: Vec<_> = descriptors(&detail).into_iter().flatten().collect();
    assert_eq!(listed, expected);
    // All took a minute and have results of one size, so the latest come first.
    let latest: Vec<_> = (0..many)
        .rev()
        .take(MOST)
        .map(|number| format!("call-{number}"))
        .collect();
    for list in [CallList::Slowest, CallList::Failed, CallList::LargestResults] {
        let detail = chosen(&replica, sunday(), "Shell", DescriptorChoice::Any, list);
        assert_eq!(detail.calls.total, many as u64);
        assert_eq!(
            (detail.totals.failed, detail.totals.calls),
            (many as u64, many as u64 + 1)
        );
        assert_eq!(ids(&detail), latest, "{list:?}");
    }

    let without_a_row = descriptor(many - 2);
    assert!(!listed.contains(&without_a_row.as_str()));
    let detail = detail_of_descriptor(&replica, sunday(), "Shell", &without_a_row);
    assert_eq!((detail.totals.calls, detail.totals.time), (1, time(1, 1, 1)));
}

#[test]
fn a_tool_that_was_not_called_has_an_empty_detail() {
    let (_fixture, replica) = copy_of(calls());
    let (_other_fixture, empty) = copy_of([]);
    let all_time = Filter::new(LONDON, DateRange::default());
    let later = Filter::new(LONDON, dates("2026-11-01", "2026-11-03"));
    for (replica, filter, name, buckets) in [
        (&replica, weekend(), "Never", 3),
        (&replica, later, "Shell", 3),
        (&empty, weekend(), "Shell", 3),
        (&empty, all_time, "Shell", 0),
    ] {
        let detail = tool(replica, filter, name);
        assert_eq!(detail.period.is_none(), buckets == 0);
        assert_eq!(
            (detail.totals, detail.descriptors.total, detail.calls.total),
            (ToolTotals::ZERO, 0, 0)
        );
        assert_eq!(
            (detail.descriptors.first, detail.calls.first, detail.sessions),
            (vec![], vec![], vec![])
        );
        let trend: Vec<_> = detail.over_time.buckets.iter().map(|bucket| bucket.totals).collect();
        assert_eq!(trend, vec![ToolTotals::ZERO; buckets]);
    }
}
