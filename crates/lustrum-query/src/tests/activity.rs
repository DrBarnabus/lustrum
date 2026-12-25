//! When a thread was working, and whose work it was. Every expected number is worked out by hand from the work described.

use lustrum_model::{Batch, Compaction, Dimension, Filter, Message, Outcome, ThreadKey, ToolCall, ToolKind};

use super::{
    facts::{batch, main_thread},
    overview::{project_key, sunday},
    work::*,
};
use crate::Replica;

fn active_minutes(replica: &Replica, filter: Filter) -> u64 {
    report(replica, filter, Dimension::Day).total.active_ms / 60_000
}

fn minutes_on_sunday(batch: Batch) -> u64 {
    let (_fixture, replica) = copy_of([batch]);
    active_minutes(&replica, sunday())
}

fn on(branch: Option<&str>, filter: Filter) -> Filter {
    Filter {
        branches: vec![branch.map(str::to_owned)],
        ..filter
    }
}

fn day(day: &str) -> Filter {
    Filter::new(LONDON, dates(day, day))
}

/// A silent message of a subagent, at times on Sunday.
fn wrote(id: &str, from: &str, to: &str) -> Message {
    let on_sunday = |time: &str| format!("2026-10-25T{time}Z");
    said(id, one_agent(), &on_sunday(from), &on_sunday(to), Vec::new())
}

fn one_agent() -> ThreadKey {
    agent("session-1", "agent-1")
}

fn in_main_turn(message: Message) -> Message {
    let thread = main_thread("session-1");
    in_turn("turn-1", Message { thread, ..message })
}

fn calling(calls: Vec<ToolCall>, message: Message) -> Message {
    Message {
        tool_calls: calls,
        ..message
    }
}

fn compaction(thread: ThreadKey, occurred_at: &str) -> Compaction {
    Compaction {
        thread,
        id: "compaction-1".to_owned(),
        occurred_at: at(occurred_at),
        triggered_by: None,
        tokens_before: None,
        tokens_after: None,
        duration_ms: None,
    }
}

#[test]
fn a_recorded_turn_counts_its_durations_and_the_events_after_them() {
    let minutes = minutes_on_sunday(Batch {
        turns: vec![turn("session-1", "turn-1", "2026-10-25T12:00Z")],
        turn_spans: vec![
            // From 12:05
            span("session-1", "turn-1", "2026-10-25T12:10Z", 5),
            // From 12:25
            span("session-1", "turn-1", "2026-10-25T12:30Z", 5),
        ],
        messages: vec![
            in_main_turn(wrote("before", "12:01", "12:02")),
            in_main_turn(wrote("during", "12:06", "12:10")),
            in_main_turn(wrote("between", "12:12", "12:14")),
            // The time since the recorded end isn't work, however short.
            in_main_turn(wrote("resumed", "12:32", "12:33")),
            in_main_turn(wrote("last", "12:36", "12:37")),
        ],
        ..batch("item-1")
    });
    assert_eq!(minutes, 5 + 5 + 5);
}

#[test]
fn a_duration_counts_only_from_its_turns_start() {
    let with_durations = |started_at: Option<&str>, durations: &[(&str, u64)]| {
        let turns = started_at.map(|started_at| turn("session-1", "turn-1", started_at));
        let spans = durations
            .iter()
            .map(|(ended_at, minutes)| span("session-1", "turn-1", ended_at, *minutes));
        minutes_on_sunday(Batch {
            turns: turns.into_iter().collect(),
            turn_spans: spans.collect(),
            messages: vec![
                in_main_turn(wrote("first", "12:02", "12:03")),
                in_main_turn(wrote("last", "12:32", "12:34")),
            ],
            ..batch("item-1")
        })
    };
    let noon = Some("2026-10-25T12:00Z");
    // 12:00 to 12:30 and 12:32 to 12:34
    assert_eq!(with_durations(noon, &[("2026-10-25T12:30Z", 30)]), 30 + 2);
    assert_eq!(with_durations(noon, &[("2026-10-25T12:30Z", 300)]), 30 + 2);
    assert_eq!(with_durations(None, &[("2026-10-25T12:30Z", 300)]), 300 + 2);
    // From event to event, 12:00 to 12:03 and 12:32 to 12:34, as if there were no duration.
    assert_eq!(with_durations(noon, &[]), 3 + 2);
    assert_eq!(with_durations(noon, &[("2026-10-25T11:58Z", 3)]), 3 + 2);
    assert_eq!(with_durations(noon, &[("2026-10-25T12:00Z", 3)]), 3 + 2);
    // 12:20 to 12:30 and 12:32 to 12:34
    let one_before = [("2026-10-25T11:58Z", 3), ("2026-10-25T12:30Z", 10)];
    assert_eq!(with_durations(noon, &one_before), 10 + 2);
}

#[test]
fn overlapping_durations_of_a_turn_count_once() {
    let minutes = minutes_on_sunday(Batch {
        turn_spans: vec![
            span("session-1", "turn-1", "2026-10-25T12:30Z", 30),
            span("session-1", "turn-1", "2026-10-25T12:20Z", 10),
            span("session-1", "turn-1", "2026-10-25T12:40Z", 20),
        ],
        ..batch("item-1")
    });
    assert_eq!(minutes, 40);
}

#[test]
fn work_in_a_duration_belongs_to_the_message_at_or_before_it() {
    let (_fixture, replica) = copy_of([Batch {
        turns: vec![turn("session-1", "turn-1", "2026-10-25T10:00Z")],
        // From 10:10
        turn_spans: vec![span("session-1", "turn-1", "2026-10-25T10:30Z", 20)],
        messages: vec![
            on_branch("main", in_main_turn(wrote("first", "10:01", "10:04"))),
            on_branch("main", in_main_turn(wrote("second", "10:08", "10:08"))),
            on_branch("till", in_main_turn(wrote("third", "10:25", "10:29"))),
        ],
        ..batch("item-1")
    }]);
    assert_eq!(active_minutes(&replica, sunday()), 20);
    assert_eq!(active_minutes(&replica, on(Some("main"), sunday())), 15);
    assert_eq!(active_minutes(&replica, on(Some("till"), sunday())), 5);
}

#[test]
fn work_before_any_message_belongs_to_the_next_one() {
    let (_fixture, replica) = copy_of([Batch {
        turn_spans: vec![span("session-1", "turn-1", "2026-10-25T12:30Z", 30)],
        messages: vec![on_branch("main", in_main_turn(wrote("later", "13:00", "13:02")))],
        ..batch("item-1")
    }]);
    assert_eq!(active_minutes(&replica, on(Some("main"), sunday())), 30 + 2);
    assert_eq!(active_minutes(&replica, on(None, sunday())), 0);
}

#[test]
fn work_without_any_message_has_no_branch() {
    let (_fixture, replica) = copy_of([Batch {
        turn_spans: vec![span("session-1", "turn-1", "2026-10-25T12:30Z", 30)],
        ..batch("item-1")
    }]);
    assert_eq!(active_minutes(&replica, on(Some("main"), sunday())), 0);
    assert_eq!(active_minutes(&replica, on(None, sunday())), 30);
}

#[test]
fn work_without_any_message_belongs_to_its_sessions_project() {
    let (_fixture, replica) = copy_of([Batch {
        sessions: vec![session("session-1", Some("shop")), session("session-2", Some("site"))],
        turn_spans: vec![
            span("session-1", "turn-1", "2026-10-25T12:30Z", 30),
            span("session-2", "turn-1", "2026-10-25T14:20Z", 20),
        ],
        ..batch("item-1")
    }]);
    let within = |project| Filter {
        projects: vec![project],
        ..sunday()
    };
    assert_eq!(active_minutes(&replica, sunday()), 50);
    assert_eq!(active_minutes(&replica, within(project_key("shop"))), 30);
    assert_eq!(active_minutes(&replica, within(project_key("site"))), 20);
    assert_eq!(active_minutes(&replica, within(None)), 0);
}

#[test]
fn work_can_belong_to_a_message_long_before_the_period() {
    let (_fixture, replica) = copy_of([Batch {
        // From 23:50
        turn_spans: vec![span("session-1", "turn-1", "2026-11-11T00:30Z", 40)],
        messages: vec![on_branch(
            "main",
            in_turn(
                "turn-1",
                said(
                    "message-1",
                    main_thread("session-1"),
                    "2026-11-10T09:00Z",
                    "2026-11-10T09:01Z",
                    Vec::new(),
                ),
            ),
        )],
        ..batch("item-1")
    }]);
    assert_eq!(active_minutes(&replica, on(Some("main"), day("2026-11-11"))), 30);
}

#[test]
fn a_gap_of_exactly_five_minutes_is_work() {
    let work = |gap_ends: &str| {
        let (_fixture, replica) = copy_of([Batch {
            messages: vec![wrote("first", "12:00", "12:01"), wrote("second", gap_ends, gap_ends)],
            ..batch("item-1")
        }]);
        report(&replica, sunday(), Dimension::Day).total.active_ms
    };
    assert_eq!(work("12:06"), 6 * 60_000);
    assert_eq!(work("12:06:00.001"), 60_000);
}

#[test]
fn time_between_turns_is_not_work() {
    let in_turn_two = |message| Message {
        turn: Some("turn-2".to_owned()),
        ..in_main_turn(message)
    };
    let minutes = minutes_on_sunday(Batch {
        turns: vec![
            turn("session-1", "turn-1", "2026-10-25T12:00Z"),
            turn("session-1", "turn-2", "2026-10-25T12:04Z"),
        ],
        messages: vec![
            in_main_turn(wrote("first", "12:01", "12:02")),
            in_turn_two(wrote("second", "12:05", "12:07")),
        ],
        ..batch("item-1")
    });
    assert_eq!(minutes, 2 + 3);
}

#[test]
fn a_message_is_work_from_its_first_record_to_its_last() {
    let call = tool_call("call-1", "Shell", "2026-10-25T12:03Z");
    let minutes = minutes_on_sunday(Batch {
        messages: vec![
            calling(vec![call], wrote("long", "12:00", "12:20")),
            wrote("after-a-gap", "12:26", "12:27"),
        ],
        ..batch("item-1")
    });
    assert_eq!(minutes, 20 + 1);
}

#[test]
fn a_compaction_is_an_event_of_a_subagent_only() {
    let with_compaction_in = |thread: ThreadKey, messages: [Message; 2]| {
        minutes_on_sunday(Batch {
            messages: messages.to_vec(),
            compactions: vec![compaction(thread, "2026-10-25T12:05Z")],
            ..batch("item-1")
        })
    };
    let messages = || [wrote("first", "12:00", "12:01"), wrote("second", "12:09", "12:09")];

    assert_eq!(with_compaction_in(one_agent(), messages()), 9);
    assert_eq!(
        with_compaction_in(main_thread("session-1"), messages().map(in_main_turn)),
        1
    );
}

/// A message from 12:00 to 12:01 with one call at 12:01, and another from 12:22 to 12:23.
fn around_one_call(kind: ToolKind, exact_start: Option<&str>, ended: Option<Outcome>) -> Batch {
    let mut call = tool_call("call-1", "Tool", "2026-10-25T12:01Z");
    call.tool.kind = kind;
    Batch {
        messages: vec![
            calling(vec![call], wrote("first", "12:00", "12:01")),
            wrote("second", "12:22", "12:23"),
        ],
        tool_starts: exact_start
            .map(|started_at| super::work::exact_start("call-1", started_at))
            .into_iter()
            .collect(),
        tool_results: ended
            .map(|outcome| result("call-1", "2026-10-25T12:21Z", outcome, None))
            .into_iter()
            .collect(),
        ..batch("item-1")
    }
}

#[test]
fn a_long_call_fills_a_gap_only_if_it_is_known_to_have_been_running() {
    let exact = Some("2026-10-25T12:02Z");
    let (succeeded, failed, denied) = (Some(Outcome::Succeeded), Some(Outcome::Failed), Some(Outcome::Denied));
    let shell = ToolKind::Shell;
    for (what, kind, start, ended, expected) in [
        ("exact and succeeded", shell, exact, succeeded, 23),
        ("exact and failed", shell, exact, failed, 23),
        // 12:00 to 12:02 and 12:21 to 12:23
        ("exact but denied", shell, exact, denied, 4),
        // 12:00 to 12:01 and 12:21 to 12:23
        ("denied", shell, None, denied, 3),
        ("derived", shell, None, succeeded, 3),
        // 12:00 to 12:02 and 12:22 to 12:23
        ("exact but unfinished", shell, exact, None, 3),
        ("unfinished", shell, None, None, 2),
        ("waiting for a person", ToolKind::Question, exact, succeeded, 4),
        ("starting a subagent", ToolKind::Subagent, exact, succeeded, 4),
    ] {
        assert_eq!(
            minutes_on_sunday(around_one_call(kind, start, ended)),
            expected,
            "{what}"
        );
    }
}

#[test]
fn a_long_call_over_midnight_counts_on_each_day() {
    let written = |id: &str, from: &str, to: &str| on_branch("main", said(id, one_agent(), from, to, Vec::new()));
    let (_fixture, replica) = copy_of([Batch {
        messages: vec![
            calling(
                vec![tool_call("call-1", "Shell", "2026-11-10T23:45Z")],
                written("first", "2026-11-10T23:44Z", "2026-11-10T23:45Z"),
            ),
            written("second", "2026-11-12T00:22Z", "2026-11-12T00:23Z"),
        ],
        tool_starts: vec![exact_start("call-1", "2026-11-10T23:46Z")],
        tool_results: vec![result("call-1", "2026-11-12T00:20Z", Outcome::Succeeded, None)],
        ..batch("item-1")
    }]);
    for (date, expected) in [("2026-11-10", 16), ("2026-11-11", 24 * 60), ("2026-11-12", 23)] {
        assert_eq!(active_minutes(&replica, day(date)), expected, "{date}");
        assert_eq!(
            active_minutes(&replica, on(Some("main"), day(date))),
            expected,
            "{date}"
        );
    }
}

#[test]
fn calls_that_end_before_they_start_still_count_from_when_they_start() {
    let call = |id: &str, called_at: &str| tool_call(id, "Shell", called_at);
    let ended = |id: &str| result(id, "2026-11-10T23:40Z", Outcome::Succeeded, None);
    let (_fixture, replica) = copy_of([Batch {
        messages: vec![calling(
            vec![call("first", "2026-11-11T00:10Z"), call("second", "2026-11-11T00:12Z")],
            said(
                "message-1",
                one_agent(),
                "2026-11-10T23:00Z",
                "2026-11-10T23:00Z",
                Vec::new(),
            ),
        )],
        tool_results: vec![ended("first"), ended("second")],
        ..batch("item-1")
    }]);
    assert_eq!(active_minutes(&replica, day("2026-11-11")), 2);
}

#[test]
fn the_rest_of_a_long_call_belongs_to_a_message_that_appears_during_it() {
    let (_fixture, replica) = copy_of([Batch {
        messages: vec![
            on_branch(
                "main",
                calling(
                    vec![tool_call("call-1", "Shell", "2026-10-25T12:01Z")],
                    wrote("first", "12:00", "12:01"),
                ),
            ),
            on_branch("till", wrote("during", "12:10", "12:11")),
            on_branch("shelf", wrote("after", "12:33", "12:34")),
        ],
        tool_starts: vec![exact_start("call-1", "2026-10-25T12:01Z")],
        tool_results: vec![result("call-1", "2026-10-25T12:30Z", Outcome::Succeeded, None)],
        ..batch("item-1")
    }]);
    assert_eq!(active_minutes(&replica, sunday()), 34);
    assert_eq!(active_minutes(&replica, on(Some("main"), sunday())), 10);
    // Up to the next message, because the end of a call isn't a message.
    assert_eq!(active_minutes(&replica, on(Some("till"), sunday())), 23);
    assert_eq!(active_minutes(&replica, on(Some("shelf"), sunday())), 1);
}

#[test]
fn overlapping_long_calls_fill_their_gaps_together() {
    let call = |id: &str, called_at: &str| tool_call(id, "Shell", called_at);
    let minutes = minutes_on_sunday(Batch {
        messages: vec![
            calling(
                vec![
                    call("first", "2026-10-25T12:01Z"),
                    call("longest", "2026-10-25T12:10Z"),
                    call("inside", "2026-10-25T12:18Z"),
                ],
                wrote("message-1", "12:00", "12:18"),
            ),
            wrote("message-2", "12:47", "12:48"),
        ],
        tool_starts: vec![
            exact_start("first", "2026-10-25T12:01Z"),
            exact_start("longest", "2026-10-25T12:10Z"),
            exact_start("inside", "2026-10-25T12:18Z"),
        ],
        tool_results: vec![
            result("first", "2026-10-25T12:20Z", Outcome::Succeeded, None),
            result("inside", "2026-10-25T12:26Z", Outcome::Failed, None),
            result("longest", "2026-10-25T12:40Z", Outcome::Succeeded, None),
        ],
        ..batch("item-1")
    });
    // From 12:40 to 12:47 nothing was running.
    assert_eq!(minutes, 40 + 1);
}

#[test]
fn a_long_call_that_outlasts_a_duration_fills_the_gaps_after_the_next_event() {
    let minutes = minutes_on_sunday(Batch {
        // From 12:00
        turn_spans: vec![span("session-1", "turn-1", "2026-10-25T12:10Z", 10)],
        messages: vec![
            in_main_turn(calling(
                vec![tool_call("call-1", "Shell", "2026-10-25T12:01Z")],
                wrote("first", "12:00", "12:01"),
            )),
            in_main_turn(wrote("resumed", "12:13", "12:14")),
            in_main_turn(wrote("last", "12:26", "12:27")),
        ],
        tool_starts: vec![exact_start("call-1", "2026-10-25T12:02Z")],
        tool_results: vec![result("call-1", "2026-10-25T12:40Z", Outcome::Succeeded, None)],
        ..batch("item-1")
    });
    // From 12:13 to 12:40
    assert_eq!(minutes, 10 + 27);
}

#[test]
fn a_day_that_the_clocks_skip_has_no_work() {
    // Apia went from the end of the 29th straight to the 31st, at 10:00 UTC on the 30th.
    let (_fixture, replica) = copy_of([Batch {
        turn_spans: vec![span("session-1", "turn-1", "2011-12-30T10:20Z", 40)],
        ..batch("item-1")
    }]);
    let days = |first, last| Filter::new("Pacific/Apia", dates(first, last));
    let skipped = || days("2011-12-30", "2011-12-30");

    assert_eq!(active_minutes(&replica, days("2011-12-29", "2011-12-31")), 40);
    assert_eq!(report(&replica, skipped(), Dimension::Day).rows, []);
    assert_eq!(active_minutes(&replica, skipped()), 0);
    assert_eq!(overview(&replica, skipped()).totals.active_ms, 0);
}
