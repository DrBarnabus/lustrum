use std::iter;

use lustrum_model::{CompactionDetail, ContextSize, Cost, FirstOf, Outcome, Project, SessionRow, TurnDetail, Usage};

use super::*;

const MINUTE: Timestamp = 60_000;
const NOW: Timestamp = 100 * MINUTE;

fn subagent(id: &str) -> ThreadId {
    ThreadId::Subagent(id.to_owned())
}

/// A thread that did nothing yet.
fn idle(thread: ThreadId) -> ThreadDetail {
    ThreadDetail {
        thread,
        subagent_type: None,
        model: None,
        effort: None,
        depth: None,
        parent: None,
        spawning_tool_call: None,
        started_at: None,
        ended_at: None,
        active_ms: 0,
        worked: Vec::new(),
        usage: Usage::ZERO,
        usage_with_subagents: Usage::ZERO,
        context_tokens: None,
        turns: Vec::new(),
        tool_calls: Vec::new(),
        unlisted_tool_calls: 0,
        compactions: Vec::new(),
        context_over_time: Vec::new(),
    }
}

fn worked(thread: ThreadId, started_at: Timestamp, ended_at: Timestamp) -> ThreadDetail {
    ThreadDetail {
        started_at: Some(started_at),
        ended_at: Some(ended_at),
        ..idle(thread)
    }
}

fn call(id: &str, started_at: Timestamp, ended_at: Option<Timestamp>) -> ToolCallDetail {
    ToolCallDetail {
        id: id.to_owned(),
        tool: "tool-shell".to_owned(),
        descriptor: Some("prune trees".to_owned()),
        started_at,
        has_exact_start: false,
        ended_at,
        outcome: ended_at.map(|_| Outcome::Succeeded),
        input_bytes: None,
        result_bytes: None,
    }
}

fn turn(id: &str, started_at: Timestamp, ended_at: Timestamp) -> TurnDetail {
    TurnDetail {
        id: id.to_owned(),
        started_by: None,
        started_at: Some(started_at),
        ended_at: Some(ended_at),
        usage: Usage::ZERO,
    }
}

fn message_at(occurred_at: Timestamp) -> ContextSize {
    ContextSize { occurred_at, tokens: 5 }
}

fn session(threads: Vec<ThreadDetail>) -> SessionDetail {
    SessionDetail {
        summary: SessionRow {
            session: SessionKey {
                agent_type: "agent-a".to_owned(),
                id: "session-1".to_owned(),
            },
            title: Some("Pears".to_owned()),
            project: Some(Project {
                root_path: "/home/sam/orchard".to_owned(),
                host: None,
                display_name: "orchard".to_owned(),
            }),
            started_at: Some(MINUTE),
            branches: Vec::new(),
            active_ms: 0,
            usage: Usage {
                cost: Cost {
                    nanodollars: Some(7),
                    unpriced_tokens: 3,
                },
                ..Usage::ZERO
            },
            tool_calls: 0,
            failed_tool_calls: 0,
            subagents: 0,
        },
        is_synced: None,
        ended_at: None,
        client_version: None,
        transcript: None,
        context_tokens: Some(1_250),
        combined_subagent_ms: 0,
        unattributed_nanodollars: None,
        tools: Vec::new(),
        threads,
        findings: FirstOf::new([].into_iter()),
    }
}

fn since(since: Timestamp) -> Presence {
    Presence {
        since: Some(since),
        ..Presence::default()
    }
}

fn described(threads: Vec<ThreadDetail>, presence: Presence) -> Description {
    describe(session(threads), presence, &Marks::default(), NOW)
}

fn in_state(state: Option<LiveState>) -> Presence {
    Presence { state, ..since(MINUTE) }
}

/// Those that are listed, each with its open call.
fn at_work(description: &Description) -> Vec<(&str, Option<&str>)> {
    let threads = description.session.at_work.first.iter();
    let threads = threads.map(|thread| {
        let name = match &thread.thread {
            ThreadId::Main => "main",
            ThreadId::Subagent(id) => id,
        };
        (name, thread.open_call.as_ref().map(|call| call.id.as_str()))
    });
    threads.collect()
}

fn has_ended(event: &LiveEvent) -> bool {
    matches!(event.event, LiveEventKind::SubagentEnded { .. })
}

#[test]
fn a_session_shows_what_is_known_of_it_and_of_its_main_thread() {
    let main = ThreadDetail {
        model: Some("model-a".to_owned()),
        ..worked(ThreadId::Main, MINUTE, NOW)
    };
    let other = ThreadDetail {
        model: Some("model-b".to_owned()),
        ..idle(subagent("pear"))
    };
    let presence = Presence {
        sources: vec!["home".to_owned(), "pi".to_owned()],
        state: Some(LiveState::Waiting),
        since: None,
    };

    let shown = described(vec![main, other], presence.clone()).session;

    let row = session(Vec::new()).summary;
    let expected = LiveSession {
        session: row.session,
        sources: presence.sources,
        state: presence.state,
        title: row.title,
        project: row.project,
        started_at: row.started_at,
        model: Some("model-a".to_owned()),
        cost: Some(row.usage.cost),
        context_tokens: Some(1_250),
        active_subagents: 0,
        at_work: FirstOf {
            total: 1,
            first: vec![ThreadAtWork {
                thread: ThreadId::Main,
                subagent_type: None,
                open_call: None,
            }],
        },
    };
    assert_eq!(shown, expected);
}

#[test]
fn the_open_call_is_the_first_that_the_thread_still_waits_for() {
    let current = |calls: &[(&str, Timestamp, Option<Timestamp>)], latest_message, presence| {
        let calling = |thread| ThreadDetail {
            tool_calls: calls.iter().map(|(id, from, to)| call(id, *from, *to)).collect(),
            context_over_time: vec![message_at(1), message_at(latest_message)],
            ..worked(thread, 1, NOW)
        };
        let busy = Presence {
            state: Some(LiveState::Busy),
            ..presence
        };
        let shown = described(vec![calling(ThreadId::Main), calling(subagent("pear"))], busy);
        let [(_, of_main), (_, of_subagent)] = at_work(&shown)[..] else {
            panic!("{shown:?}");
        };
        assert_eq!(of_main, of_subagent);
        of_main.map(str::to_owned)
    };
    let open: &[_] = &[("done", 10, Some(20)), ("second", 12, None), ("first", 11, None)];

    assert_eq!(current(open, 10, since(5)).as_deref(), Some("first"));
    assert_eq!(current(open, 10, Presence::default()).as_deref(), Some("first"));
    assert_eq!(current(open, 11, since(5)).as_deref(), Some("first"));
    assert_eq!(current(open, 30, since(5)), None, "a later message");
    assert_eq!(current(open, 10, since(30)), None, "a later process");
    assert_eq!(current(&open[..1], 10, since(5)), None);
}

#[test]
fn who_is_at_work_depends_on_the_state_of_the_session() {
    use LiveState::{Background, Busy, Idle, Waiting};
    let threads = |has_open_call: bool| {
        let calls = |id| has_open_call.then(|| call(id, NOW - 5, None)).into_iter().collect();
        let main = ThreadDetail {
            tool_calls: calls("toolu_1"),
            ..worked(ThreadId::Main, MINUTE, NOW)
        };
        let pear = ThreadDetail {
            tool_calls: calls("toolu_2"),
            ..worked(subagent("pear"), MINUTE, NOW)
        };
        vec![main, pear]
    };
    let calling: &[_] = &[("main", Some("toolu_1")), ("pear", Some("toolu_2"))];
    let between_calls: &[_] = &[("main", None), ("pear", None)];
    for (state, calling, between_calls) in [
        (Some(Busy), calling, between_calls),
        (Some(Waiting), calling, between_calls),
        (Some(Background), &calling[1..], &between_calls[1..]),
        (Some(Idle), &[], &[]),
        (None, calling, &between_calls[1..]),
    ] {
        for (has_open_call, expected) in [(true, calling), (false, between_calls)] {
            let shown = described(threads(has_open_call), in_state(state));

            assert_eq!(at_work(&shown), expected, "{state:?} {has_open_call}");
            assert_eq!(shown.session.at_work.total, expected.len() as u64);
            assert_eq!(shown.session.active_subagents, 1, "{state:?}");
        }
    }
}

#[test]
fn of_many_threads_at_work_the_first_are_listed_and_all_are_counted() {
    let over = worked(subagent("over"), MINUTE, 2 * MINUTE);
    let subagents = (0..25).map(|number| ThreadDetail {
        subagent_type: Some("picker".to_owned()),
        ..worked(subagent(&number.to_string()), MINUTE + number, NOW)
    });
    let threads: Vec<_> = [worked(ThreadId::Main, MINUTE, NOW), over]
        .into_iter()
        .chain(subagents)
        .collect();

    let shown = described(threads, in_state(Some(LiveState::Busy)));

    let FirstOf { total, first } = &shown.session.at_work;
    assert_eq!((*total, shown.session.active_subagents), (26, 25));
    let listed: Vec<_> = at_work(&shown).into_iter().map(|(name, _)| name.to_owned()).collect();
    let expected = iter::once("main".to_owned()).chain((0..19).map(|number| number.to_string()));
    assert_eq!(listed, expected.collect::<Vec<_>>());
    assert_eq!(first[0].subagent_type, None);
    assert!(
        first[1..]
            .iter()
            .all(|thread| thread.subagent_type.as_deref() == Some("picker"))
    );
}

#[test]
fn a_main_thread_that_has_finished_is_not_at_work_while_a_subagent_is() {
    let reply_at = NOW - 100;
    let finished = |threads: &[ThreadId]| Marks {
        finished: threads.iter().map(|thread| (thread.clone(), reply_at)).collect(),
        ..Marks::default()
    };
    // The duration of its turn was recorded after its final reply.
    let main = || ThreadDetail {
        turns: vec![turn("turn-1", MINUTE, reply_at + 10)],
        tool_calls: vec![call("toolu_1", MINUTE, Some(2 * MINUTE))],
        context_over_time: vec![message_at(reply_at)],
        ..worked(ThreadId::Main, MINUTE, reply_at + 10)
    };
    let pear = || worked(subagent("pear"), MINUTE, reply_at);
    let replying = || ThreadDetail {
        context_over_time: vec![message_at(reply_at), message_at(NOW - 50)],
        ..main()
    };
    let calling = |started_at| ThreadDetail {
        tool_calls: vec![call("toolu_2", started_at, None)],
        ..main()
    };
    let only_main = finished(&[ThreadId::Main]);
    let both = finished(&[ThreadId::Main, subagent("pear")]);
    let prompted_at = |at| Marks {
        prompted_at: Some(at),
        ..finished(&[ThreadId::Main])
    };
    let (answered, prompted) = (prompted_at(MINUTE), prompted_at(NOW - 50));
    let nobody = Marks::default();
    for state in [LiveState::Busy, LiveState::Waiting] {
        for (what, threads, marks, expected) in [
            (
                "a subagent works on",
                vec![main(), pear()],
                &only_main,
                &[("pear", None)][..],
            ),
            (
                "no final reply",
                vec![main(), pear()],
                &nobody,
                &[("main", None), ("pear", None)],
            ),
            (
                "the subagent has finished",
                vec![main(), pear()],
                &both,
                &[("main", None)],
            ),
            ("no subagent", vec![main()], &only_main, &[("main", None)]),
            (
                "a prompt",
                vec![main(), pear()],
                &prompted,
                &[("main", None), ("pear", None)],
            ),
            ("an earlier prompt", vec![main(), pear()], &answered, &[("pear", None)]),
            (
                "a message",
                vec![replying(), pear()],
                &only_main,
                &[("main", None), ("pear", None)],
            ),
            (
                "a call",
                vec![calling(NOW - 50), pear()],
                &only_main,
                &[("main", Some("toolu_2")), ("pear", None)],
            ),
            (
                "a call that the final reply left open",
                vec![calling(reply_at), pear()],
                &only_main,
                &[("main", Some("toolu_2")), ("pear", None)],
            ),
        ] {
            let shown = describe(session(threads), in_state(Some(state)), marks, NOW);

            assert_eq!(at_work(&shown), expected, "{what}, {state:?}");
        }
    }
}

#[test]
fn a_subagent_that_has_finished_is_not_at_work_whatever_call_it_left_open() {
    let pear = ThreadDetail {
        tool_calls: vec![call("toolu_1", NOW - 10, None)],
        ..worked(subagent("pear"), MINUTE, NOW - 5)
    };
    let marks = Marks {
        finished: [(subagent("pear"), NOW - 5)].into(),
        ..Marks::default()
    };
    let main = worked(ThreadId::Main, MINUTE, NOW);

    let shown = describe(session(vec![main, pear]), in_state(Some(LiveState::Busy)), &marks, NOW);

    assert_eq!(at_work(&shown), [("main", None)]);
    assert!(shown.events.iter().any(has_ended));
}

#[test]
fn a_subagent_of_a_subagent_is_at_work_until_that_one_has_its_answer() {
    let threads = |answered_at| {
        let pear = ThreadDetail {
            tool_calls: vec![call("toolu_spawn", MINUTE, answered_at)],
            ..worked(subagent("pear"), MINUTE, NOW)
        };
        let plum = ThreadDetail {
            parent: Some(subagent("pear")),
            spawning_tool_call: Some("toolu_spawn".to_owned()),
            ..worked(subagent("plum"), 2 * MINUTE, NOW - 10)
        };
        vec![worked(ThreadId::Main, MINUTE, NOW), pear, plum]
    };
    let busy = || in_state(Some(LiveState::Busy));

    let waiting = described(threads(None), busy());
    let expected = [("main", None), ("pear", Some("toolu_spawn")), ("plum", None)];
    assert_eq!(at_work(&waiting), expected);
    let answered = described(threads(Some(NOW - 5)), busy());
    assert_eq!(at_work(&answered), [("main", None), ("pear", None)]);
}

#[test]
fn a_subagent_is_active_until_it_is_known_to_have_ended_or_says_nothing() {
    let latest = NOW - 4 * MINUTE;
    let thread = || worked(subagent("pear"), MINUTE, latest);
    let waiting = |from: Timestamp, latest_message| ThreadDetail {
        tool_calls: vec![call("toolu_1", from, None)],
        context_over_time: vec![message_at(latest_message)],
        ..worked(subagent("pear"), MINUTE, from)
    };
    let end = latest + 5 * MINUTE;
    for (what, thread, finished_at, presence, active, changes_at) in [
        ("at work", thread(), None, since(MINUTE), 1, Some(end)),
        ("went on", thread(), Some(latest - 1), since(MINUTE), 1, Some(end)),
        ("finished", thread(), Some(latest), since(MINUTE), 0, None),
        ("of an earlier process", thread(), None, since(latest + 1), 0, None),
        ("never began", idle(subagent("pear")), None, since(MINUTE), 0, None),
        (
            "silent",
            worked(subagent("pear"), MINUTE, NOW - 5 * MINUTE),
            None,
            since(MINUTE),
            0,
            None,
        ),
        (
            "in a long call",
            waiting(NOW - 59 * MINUTE, NOW - 59 * MINUTE),
            None,
            since(MINUTE),
            1,
            Some(NOW + MINUTE),
        ),
        (
            "in a call without an end",
            waiting(NOW - 60 * MINUTE, NOW - 60 * MINUTE),
            None,
            since(MINUTE),
            0,
            None,
        ),
        (
            "forgot a call",
            waiting(10 * MINUTE, 11 * MINUTE),
            None,
            since(MINUTE),
            0,
            None,
        ),
    ] {
        let marks = Marks {
            finished: finished_at.map(|at| (subagent("pear"), at)).into_iter().collect(),
            ..Marks::default()
        };
        let threads = vec![worked(ThreadId::Main, MINUTE, NOW), thread];

        let description = describe(session(threads), presence, &marks, NOW);

        assert_eq!(description.session.active_subagents, active, "{what}");
        assert_eq!(description.changes_at, changes_at, "{what}");
        let ends = description.events.iter().filter(|event| has_ended(event)).count();
        assert_eq!(ends, usize::from(active == 0 && what != "never began"), "{what}");
    }
}

#[test]
fn a_subagent_that_has_been_answered_for_has_ended_unless_it_goes_on_or_was_only_launched() {
    let launched = Marks {
        launches: [("toolu_spawn".to_owned(), NOW)].into(),
        ..Marks::default()
    };
    for (answered_at, marks, active) in [
        (None, Marks::default(), 1),
        (Some(NOW - 1), Marks::default(), 0),
        (Some(NOW), Marks::default(), 0),
        (Some(NOW - 11), Marks::default(), 1),
        (Some(NOW), launched, 1),
    ] {
        let main = ThreadDetail {
            tool_calls: vec![call("toolu_spawn", MINUTE, answered_at)],
            ..worked(ThreadId::Main, MINUTE, NOW)
        };
        let spawned = ThreadDetail {
            spawning_tool_call: Some("toolu_spawn".to_owned()),
            ..worked(subagent("pear"), MINUTE, NOW - 10)
        };

        let shown = describe(session(vec![main, spawned]), since(MINUTE), &marks, NOW);

        assert_eq!(shown.session.active_subagents, active, "{answered_at:?} {marks:?}");
        assert_eq!(shown.events.iter().any(has_ended), active == 0);
    }
}

#[test]
fn a_session_waits_for_a_tool_if_its_main_thread_or_an_active_subagent_does() {
    let calling = |thread, at| ThreadDetail {
        tool_calls: vec![call("toolu_1", at, None)],
        ..worked(thread, at, at)
    };
    for (thread, since, expected) in [
        (calling(ThreadId::Main, NOW - 90 * MINUTE), None, true),
        (calling(ThreadId::Main, NOW - 90 * MINUTE), Some(NOW - MINUTE), false),
        (calling(subagent("pear"), NOW - 59 * MINUTE), None, true),
        (calling(subagent("pear"), NOW - 60 * MINUTE), None, false),
        (worked(ThreadId::Main, MINUTE, NOW), None, false),
        (worked(subagent("pear"), MINUTE, NOW), None, false),
    ] {
        let detail = session(vec![thread]);
        assert_eq!(
            waits_for_tool(&detail, since, &Marks::default(), NOW),
            expected,
            "{detail:?}"
        );
    }
}

#[test]
fn the_feed_has_every_kind_of_event_in_the_order_they_began() {
    let compaction = |id: &str, occurred_at| CompactionDetail {
        id: id.to_owned(),
        occurred_at,
        triggered_by: None,
        tokens_before: None,
        tokens_after: None,
        duration_ms: None,
    };
    let main = ThreadDetail {
        turns: vec![turn("turn-1", 10, 90), turn("turn-2", 91, 95)],
        tool_calls: vec![call("toolu_1", 20, Some(60)), call("toolu_2", 92, None)],
        compactions: vec![compaction("compaction-1", 70)],
        ..worked(ThreadId::Main, 10, 95)
    };
    let pear = ThreadDetail {
        subagent_type: Some("picker".to_owned()),
        turns: vec![turn("not listed", 21, 50)],
        tool_calls: vec![call("toolu_3", 30, Some(40))],
        compactions: vec![compaction("compaction-2", 45)],
        ..worked(subagent("pear"), 21, 50)
    };

    let events = described(vec![main, pear], Presence::default()).events;

    let shown: Vec<_> = events
        .iter()
        .map(|event| {
            let is_main = event.thread == ThreadId::Main;
            let name = match &event.event {
                LiveEventKind::Turn(turn) => turn.id.clone(),
                LiveEventKind::ToolCall(call) => call.id.clone(),
                LiveEventKind::Compaction(compaction) => compaction.id.clone(),
                LiveEventKind::SubagentStarted { .. } => "started".to_owned(),
                LiveEventKind::SubagentEnded { started_at, .. } => format!("ended after {started_at:?}"),
            };
            let expected_type = (!is_main).then_some("picker");
            assert_eq!(event.subagent_type.as_deref(), expected_type, "{name}");
            (is_main, name, event.began_at().unwrap(), event.latest_at().unwrap())
        })
        .collect();
    let expected = [
        (true, "turn-1", 10, 90),
        (true, "toolu_1", 20, 60),
        (false, "started", 21, 21),
        (false, "toolu_3", 30, 40),
        (false, "compaction-2", 45, 45),
        (false, "ended after Some(21)", 50, 50),
        (true, "compaction-1", 70, 70),
        (true, "turn-2", 91, 95),
        (true, "toolu_2", 92, 92),
    ];
    assert_eq!(
        shown,
        expected.map(|(is_main, name, from, to)| (is_main, name.to_owned(), from, to))
    );
}

#[test]
fn the_feed_keeps_the_last_events_and_what_was_still_going_on() {
    let calls = (0..5_000).map(|number| call(&number.to_string(), 100 + number, Some(101 + number)));
    let main = ThreadDetail {
        turns: vec![turn("old", 1, 50), turn("current", 60, 6_000)],
        tool_calls: iter::once(call("long", 70, Some(5_500))).chain(calls).collect(),
        ..worked(ThreadId::Main, 1, 6_000)
    };

    let events = described(vec![main], Presence::default()).events;

    assert_eq!(events.len(), LivePicture::MOST_EVENTS);
    let begun: Vec<_> = events.iter().filter_map(LiveEvent::began_at).collect();
    assert_eq!(begun[..3], [60, 70, 100 + 5_000 - 198]);
    assert_eq!(begun.last(), Some(&5_099));
}

#[test]
fn an_event_names_the_type_of_a_subagent_whose_start_is_no_longer_in_the_feed() {
    let calls = (0..300).map(|number| call(&number.to_string(), MINUTE + number, Some(MINUTE + number)));
    let pear = ThreadDetail {
        subagent_type: Some("picker".to_owned()),
        tool_calls: calls.collect(),
        ..worked(subagent("pear"), MINUTE, MINUTE + 300)
    };

    let events = described(vec![pear], Presence::default()).events;

    let is_start = |event: &LiveEvent| matches!(event.event, LiveEventKind::SubagentStarted { .. });
    assert!(!events.iter().any(is_start));
    assert!(
        events
            .iter()
            .all(|event| event.subagent_type.as_deref() == Some("picker"))
    );
    let last = events.last().map(|event| &event.event);
    let end = LiveEventKind::SubagentEnded {
        started_at: Some(MINUTE),
        ended_at: MINUTE + 300,
    };
    assert_eq!(last, Some(&end));
}

#[test]
fn a_subagent_whose_start_is_not_known_still_ends() {
    let pear = ThreadDetail {
        started_at: None,
        ..worked(subagent("pear"), MINUTE, 2 * MINUTE)
    };

    let events = described(vec![pear], Presence::default()).events;

    let expected = LiveEvent {
        thread: subagent("pear"),
        subagent_type: None,
        event: LiveEventKind::SubagentEnded {
            started_at: None,
            ended_at: 2 * MINUTE,
        },
    };
    assert_eq!(events, [expected]);
}
