//! One session is read from SQLite, but must have the same numbers as in the answers of the worker.

use std::{collections::HashSet, path::Path};

use lustrum_dataset::Spec;
use lustrum_model::{
    Batch, ClientRequest, Compaction, CompactionDetail, ContextSize, Cost, DateRange, Evidence, Filter, Finding,
    FirstOf, Involved, Message, ModelCall, Outcome, ResultSizes, Session, SessionDetail, SessionKey, SessionRow,
    StartedBy, Thread, ThreadDetail, ThreadId, ThreadKey, TimeSpan, Tokens, Tool, ToolCall, ToolCallDetail, ToolKind,
    ToolRow, ToolTime, ToolTotals, TranscriptLocation, Turn, TurnDetail, Usage,
};
use lustrum_protocol::frame::Frame;
use lustrum_store::MOST_LISTED_CALLS;
use proptest::{collection::vec, option, prelude::*};

use super::{
    Fixture,
    facts::{AGENT, SOURCES, batch, client_request, main_thread},
    overview::minutes,
    sums::{Work, work},
    work::*,
};

fn all_time() -> Filter {
    Filter::new(LONDON, DateRange::default())
}

pub fn detail(fixture: &Fixture, session: &str) -> SessionDetail {
    let mut reader = fixture.reader();
    let snapshot = reader.snapshot().unwrap();
    let id = snapshot.find_session(session, None).unwrap().unwrap();
    snapshot.session(id).unwrap()
}

/// Cost, unpriced tokens and all tokens.
fn numbers(usage: &Usage) -> [u64; 3] {
    [
        usage.cost.nanodollars.unwrap_or(0),
        usage.cost.unpriced_tokens,
        usage.tokens.total(),
    ]
}

fn added<'a>(usage: impl Iterator<Item = &'a Usage>) -> [u64; 3] {
    usage.map(numbers).fold([0; 3], |sum, more| {
        std::array::from_fn(|index| sum[index] + more[index])
    })
}

/// Checks a session against its row in the list for all time, and its parts against the whole.
fn assert_adds_up(session: &SessionDetail, row: &SessionRow) {
    assert_eq!(session.summary, *row);
    let whole = numbers(&row.usage);
    let threads = &session.threads;
    assert_eq!(added(threads.iter().map(|thread| &thread.usage)), whole);
    let roots = threads.iter().filter(|thread| thread.parent.is_none());
    assert_eq!(added(roots.map(|thread| &thread.usage_with_subagents)), whole);

    let active = threads.iter().map(|thread| thread.active_ms);
    assert!(active.clone().all(|active_ms| active_ms <= row.active_ms));
    assert!(active.clone().sum::<u64>() >= row.active_ms);
    let of_subagents = threads.iter().filter(|thread| thread.thread != ThreadId::Main);
    assert_eq!(
        of_subagents.map(|thread| thread.active_ms).sum::<u64>(),
        session.combined_subagent_ms
    );

    let calls: Vec<_> = threads.iter().flat_map(|thread| &thread.tool_calls).collect();
    for tool in &session.tools {
        let of_tool = calls.iter().copied().filter(|call| call.tool == tool.tool.name);
        assert_eq!(ToolTotals::of(of_tool), tool.totals);
    }
    let called = |count: fn(&ToolTotals) -> u64| session.tools.iter().map(|tool| count(&tool.totals)).sum::<u64>();
    assert_eq!(called(|totals| totals.calls), row.tool_calls);
    assert_eq!(called(|totals| totals.failed), row.failed_tool_calls);
    assert_eq!(calls.len() as u64, row.tool_calls);
}

#[test]
fn every_session_of_a_dataset_has_the_numbers_of_its_row() {
    let mut fixture = Fixture::new();
    lustrum_dataset::load(&mut fixture.store, Spec::new(6, 20_000)).unwrap();
    let (replica, _) = fixture.rebuild();
    let page = sessions(&replica, all_time());
    assert!(page.total > 50);
    let (mut nested, mut unattributed) = (0, 0);
    for row in &page.rows {
        let session = detail(&fixture, &row.session.id);
        assert_adds_up(&session, row);
        nested += session.threads.iter().filter(|thread| thread.depth > Some(1)).count();
        unattributed += usize::from(session.unattributed_nanodollars.is_some());
    }
    assert!(nested > 0 && unattributed > 0);
}

#[derive(Debug, Clone)]
struct Requested {
    source: usize,
    session: usize,
    subagent: Option<u32>,
    /// From the start of the first day on which there can be other work.
    hour: i64,
    hours: i64,
    model: &'static str,
}

prop_compose! {
    /// Often on a day before or after all other work.
    fn requested()(
        source in 0..SOURCES.len(),
        session in 0..2_usize,
        subagent in option::of(1..3_u32),
        hour in -10 * 24..14 * 24_i64,
        hours in 0..72_i64,
        model in prop_oneof![Just("model-a"), Just("model-c")],
    ) -> Requested {
        Requested { source, session, subagent, hour, hours, model }
    }
}

fn batches_with(work: &Work, requests: &[Requested]) -> Vec<Batch> {
    let mut batches = work.batches();
    for (number, requested) in requests.iter().enumerate() {
        let batch = &mut batches[requested.source];
        let session = &batch.sessions[requested.session].id;
        let thread = match requested.subagent {
            Some(subagent) => agent(session, &format!("agent-{subagent}")),
            None => main_thread(session),
        };
        batch.client_requests.push(ClientRequest {
            thread,
            started_at: work.time(requested.hour * 60),
            ended_at: work.time((requested.hour + requested.hours) * 60),
            model_calls: vec![call(requested.model, 7, 1)],
            ..client_request(&format!("request-{number}"), 0)
        });
    }
    batches
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 20, ..ProptestConfig::default() })]

    #[test]
    fn whatever_happened_every_session_has_the_numbers_of_its_row(work in work(), requests in vec(requested(), 0..4)) {
        let batches = batches_with(&work, &requests);
        let used: HashSet<_> = batches
            .iter()
            .flat_map(|batch| {
                let messages = batch.messages.iter().map(|message| &message.thread.session);
                messages.chain(batch.client_requests.iter().map(|request| &request.thread.session))
            })
            .cloned()
            .collect();
        let (fixture, replica) = copy_of(batches);

        let page = sessions(&replica, all_time());

        let listed: HashSet<_> = page.rows.iter().map(|row| row.session.id.clone()).collect();
        prop_assert_eq!(listed, used);
        for row in &page.rows {
            assert_adds_up(&detail(&fixture, &row.session.id), row);
        }
    }
}

/// Percentiles don't add up, so they can only be compared for a session that is alone.
#[test]
fn the_tools_of_a_session_are_those_of_the_tool_report() {
    let busiest = |batches: &[Batch]| {
        let calls = |batch: &Batch| {
            batch
                .messages
                .iter()
                .map(|message| message.tool_calls.len())
                .sum::<usize>()
        };
        let busiest = batches.iter().max_by_key(|batch| calls(batch)).unwrap();
        busiest.messages[0].thread.session.clone()
    };
    for seed in 1..4 {
        let spec = Spec::new(seed, 5_000);
        let batches: Vec<_> = lustrum_dataset::batches(spec).collect();
        let id = busiest(&batches);
        let mut fixture = Fixture::new();
        for source in lustrum_dataset::sources() {
            fixture.store.register_source(&source).unwrap();
        }
        let of_session = |batch: &&Batch| {
            let mut threads = batch.messages.iter().map(|message| &message.thread);
            threads.any(|thread| thread.session == id)
        };
        for batch in batches.iter().filter(of_session) {
            fixture.store.apply(batch).unwrap();
        }
        let (replica, _) = fixture.rebuild();

        let session = detail(&fixture, &id);

        let report = tool_report(&replica, all_time());
        assert!(report.total.calls > 50, "{seed}");
        assert_eq!(session.tools, report.rows, "{seed}");
    }
}

const SESSION: &str = "session-1";

fn noon(time: &str) -> i64 {
    at(&format!("2026-10-25T{time}Z"))
}

fn wrote(id: &str, thread: ThreadKey, from: &str, to: &str, model_calls: Vec<ModelCall>) -> Message {
    let on_sunday = |time: &str| format!("2026-10-25T{time}Z");
    said(id, thread, &on_sunday(from), &on_sunday(to), model_calls)
}

fn shell(id: &str, called_at: &str) -> ToolCall {
    ToolCall {
        descriptor: Some("cargo build".to_owned()),
        input_bytes: Some(40),
        ..tool_call(id, "Shell", &format!("2026-10-25T{called_at}Z"))
    }
}

fn spawn(id: &str, called_at: &str) -> ToolCall {
    let mut call = tool_call(id, "Spawn", &format!("2026-10-25T{called_at}Z"));
    call.tool.kind = ToolKind::Subagent;
    call
}

fn ended(id: &str, ended_at: &str, outcome: Outcome, result_bytes: Option<u64>) -> lustrum_model::ToolResult {
    result(id, &format!("2026-10-25T{ended_at}Z"), outcome, result_bytes)
}

fn compaction(thread: ThreadKey, id: &str, occurred_at: &str) -> Compaction {
    Compaction {
        thread,
        id: id.to_owned(),
        occurred_at: noon(occurred_at),
        triggered_by: Some("auto".to_owned()),
        tokens_before: Some(1_200),
        tokens_after: Some(400),
        duration_ms: Some(30),
    }
}

fn small_session() -> Batch {
    let main = || main_thread(SESSION);
    let [first, nested, lost] = ["agent-1", "agent-2", "agent-3"].map(|id| agent(SESSION, id));
    let mut with_cache = call("model-a", 100, 10);
    with_cache.tokens.cache_read = 1_000;
    Batch {
        sessions: vec![Session {
            first_event_at: Some(noon("12:00")),
            last_event_at: Some(noon("12:41")),
            title: Some("Fix the till".to_owned()),
            client_version: Some("2.1".to_owned()),
            ..session(SESSION, Some("shop"))
        }],
        threads: vec![
            // Its parent is only known from the call.
            Thread {
                model: Some("a-nickname".to_owned()),
                effort: Some("low".to_owned()),
                depth: Some(1),
                spawning_tool_call: Some("spawn-1".to_owned()),
                ..subagent(first.clone(), Some("reviewer"))
            },
            Thread {
                parent: Some(first.thread.clone()),
                spawning_tool_call: Some("spawn-2".to_owned()),
                ..subagent(nested.clone(), Some("explorer"))
            },
            subagent(lost.clone(), None),
        ],
        turns: vec![Turn {
            started_by: Some(StartedBy::Person),
            ..turn(SESSION, "turn-1", "2026-10-25T12:00Z")
        }],
        turn_spans: vec![span(SESSION, "turn-1", "2026-10-25T12:10Z", 10)],
        messages: vec![
            on_branch(
                "main",
                in_turn(
                    "turn-1",
                    Message {
                        effort: Some("high".to_owned()),
                        context_tokens: Some(1_100),
                        tool_calls: vec![spawn("spawn-1", "12:02"), shell("denied", "12:02")],
                        ..wrote("priced", main(), "12:01", "12:02", vec![with_cache])
                    },
                ),
            ),
            in_turn(
                "turn-1",
                Message {
                    context_tokens: Some(1_200),
                    tool_calls: vec![shell("failed", "12:09")],
                    ..wrote("unpriced", main(), "12:09", "12:09", vec![call("model-c", 7, 0)])
                },
            ),
            in_turn(
                "turn-1",
                Message {
                    context_tokens: Some(500),
                    tool_calls: vec![shell("unfinished", "12:13")],
                    ..wrote("after-the-end", main(), "12:12", "12:13", vec![call("model-a", 10, 0)])
                },
            ),
            wrote("without-turn", main(), "12:40", "12:41", vec![call("model-a", 3, 0)]),
            on_branch(
                "till",
                Message {
                    tool_calls: vec![spawn("spawn-2", "12:04")],
                    ..wrote("by-first", first, "12:03", "12:05", vec![call("model-b", 10, 0)])
                },
            ),
            Message {
                tool_calls: vec![shell("long", "12:05")],
                ..wrote(
                    "by-nested",
                    nested.clone(),
                    "12:04",
                    "12:06",
                    vec![call("model-a", 5, 0)],
                )
            },
            wrote("by-lost", lost, "12:30", "12:32", vec![call("model-a", 1, 0)]),
        ],
        client_requests: vec![ClientRequest {
            thread: main(),
            started_at: noon("12:11"),
            ended_at: noon("12:55"),
            turn: Some("turn-1".to_owned()),
            model_calls: vec![call("model-a", 50, 0)],
            ..client_request("request-1", 0)
        }],
        tool_starts: vec![
            exact_start("failed", "2026-10-25T12:09Z"),
            exact_start("long", "2026-10-25T12:06Z"),
        ],
        tool_results: vec![
            ended("spawn-1", "12:08", Outcome::Succeeded, None),
            ended("denied", "12:03", Outcome::Denied, Some(12)),
            ended("failed", "12:10", Outcome::Failed, Some(300)),
            ended("spawn-2", "12:07", Outcome::Succeeded, None),
            ended("long", "12:20", Outcome::Succeeded, Some(5_000)),
            ended("only-mentioned", "12:50", Outcome::Failed, Some(1)),
        ],
        compactions: vec![
            compaction(main(), "compaction-1", "12:11"),
            compaction(nested, "compaction-2", "12:22"),
        ],
        ..batch("item-1")
    }
}

fn used(nanodollars: u64, unpriced_tokens: u64, input: u64, output: u64, cache_read: u64) -> Usage {
    Usage {
        cost: Cost {
            nanodollars: Some(nanodollars),
            unpriced_tokens,
        },
        tokens: Tokens {
            input,
            output,
            cache_read,
            ..Tokens::default()
        },
    }
}

fn listed(id: &str, tool: &str, times: (&str, Option<&str>), outcome: Option<Outcome>) -> ToolCallDetail {
    let is_shell = tool == "Shell";
    ToolCallDetail {
        id: id.to_owned(),
        tool: tool.to_owned(),
        descriptor: is_shell.then(|| "cargo build".to_owned()),
        started_at: noon(times.0),
        has_exact_start: false,
        ended_at: times.1.map(noon),
        outcome,
        input_bytes: is_shell.then_some(40),
        result_bytes: None,
    }
}

fn compacted(id: &str, occurred_at: &str) -> CompactionDetail {
    CompactionDetail {
        id: id.to_owned(),
        occurred_at: noon(occurred_at),
        triggered_by: Some("auto".to_owned()),
        tokens_before: Some(1_200),
        tokens_after: Some(400),
        duration_ms: Some(30),
    }
}

fn worked(from: &str, to: &str) -> TimeSpan {
    TimeSpan {
        start: noon(from),
        end: noon(to),
    }
}

fn thread(thread: ThreadId, from: &str, to: &str, active_minutes: i64, usage: Usage) -> ThreadDetail {
    ThreadDetail {
        thread,
        subagent_type: None,
        model: Some("model-a".to_owned()),
        effort: None,
        depth: None,
        parent: None,
        spawning_tool_call: None,
        started_at: Some(noon(from)),
        ended_at: Some(noon(to)),
        active_ms: minutes(active_minutes),
        worked: vec![worked(from, to)],
        usage,
        usage_with_subagents: usage,
        context_tokens: None,
        turns: Vec::new(),
        tool_calls: Vec::new(),
        unlisted_tool_calls: 0,
        compactions: Vec::new(),
        context_over_time: Vec::new(),
    }
}

fn expected_threads() -> [ThreadDetail; 4] {
    let subagent = |number: u32| ThreadId::Subagent(format!("agent-{number}"));
    let context = |time, tokens| ContextSize {
        occurred_at: noon(time),
        tokens,
    };
    let main = ThreadDetail {
        effort: Some("high".to_owned()),
        // With those of the first and the nested subagent.
        usage_with_subagents: used(388, 7, 185, 10, 1_000),
        context_tokens: Some(500),
        turns: vec![TurnDetail {
            id: "turn-1".to_owned(),
            started_by: Some(StartedBy::Person),
            started_at: Some(noon("12:00")),
            ended_at: Some(noon("12:13")),
            usage: used(300 + 10, 7, 100 + 7 + 10, 10, 1_000),
        }],
        tool_calls: vec![
            listed("spawn-1", "Spawn", ("12:02", Some("12:08")), Some(Outcome::Succeeded)),
            ToolCallDetail {
                result_bytes: Some(12),
                ..listed("denied", "Shell", ("12:02", Some("12:03")), Some(Outcome::Denied))
            },
            ToolCallDetail {
                has_exact_start: true,
                result_bytes: Some(300),
                ..listed("failed", "Shell", ("12:09", Some("12:10")), Some(Outcome::Failed))
            },
            listed("unfinished", "Shell", ("12:13", None), None),
        ],
        compactions: vec![compacted("compaction-1", "12:11")],
        context_over_time: vec![context("12:01", 1_100), context("12:09", 1_200), context("12:12", 500)],
        worked: vec![
            worked("12:00", "12:10"),
            worked("12:12", "12:13"),
            worked("12:40", "12:41"),
        ],
        // The recorded 10 minutes, and 12:12 to 12:13 and 12:40 to 12:41. The costs are 300, 10, 3 and 50.
        ..thread(
            ThreadId::Main,
            "12:00",
            "12:41",
            10 + 1 + 1,
            used(363, 7, 170, 10, 1_000),
        )
    };
    let first = ThreadDetail {
        subagent_type: Some("reviewer".to_owned()),
        model: Some("model-b".to_owned()),
        effort: Some("low".to_owned()),
        depth: Some(1),
        parent: Some(ThreadId::Main),
        spawning_tool_call: Some("spawn-1".to_owned()),
        usage_with_subagents: used(25, 0, 15, 0, 0),
        tool_calls: vec![listed(
            "spawn-2",
            "Spawn",
            ("12:04", Some("12:07")),
            Some(Outcome::Succeeded),
        )],
        ..thread(subagent(1), "12:03", "12:07", 4, used(20, 0, 10, 0, 0))
    };
    let nested = ThreadDetail {
        subagent_type: Some("explorer".to_owned()),
        parent: Some(subagent(1)),
        spawning_tool_call: Some("spawn-2".to_owned()),
        tool_calls: vec![ToolCallDetail {
            has_exact_start: true,
            result_bytes: Some(5_000),
            ..listed("long", "Shell", ("12:06", Some("12:20")), Some(Outcome::Succeeded))
        }],
        compactions: vec![compacted("compaction-2", "12:22")],
        ..thread(subagent(2), "12:04", "12:22", 18, used(5, 0, 5, 0, 0))
    };
    let lost = thread(subagent(3), "12:30", "12:32", 2, used(1, 0, 1, 0, 0));
    [main, first, nested, lost]
}

fn expected_tools() -> [ToolRow; 2] {
    let row = |name: &str, kind, totals| ToolRow {
        tool: Tool {
            name: name.to_owned(),
            kind,
            mcp_server: None,
        },
        totals,
    };
    [
        row(
            "Shell",
            ToolKind::Shell,
            ToolTotals {
                calls: 4,
                succeeded: 1,
                failed: 1,
                denied: 1,
                time: Some(ToolTime {
                    total_ms: minutes(1 + 14),
                    p50_ms: minutes(1),
                    p95_ms: minutes(14),
                    exactly_timed_calls: 2,
                    exact_p50_ms: Some(minutes(1)),
                    exact_p95_ms: Some(minutes(14)),
                }),
                results: Some(ResultSizes {
                    total_bytes: 5_300,
                    largest_bytes: 5_000,
                }),
            },
        ),
        row(
            "Spawn",
            ToolKind::Subagent,
            ToolTotals {
                calls: 2,
                succeeded: 2,
                time: Some(ToolTime {
                    total_ms: minutes(6 + 3),
                    p50_ms: minutes(3),
                    p95_ms: minutes(6),
                    exactly_timed_calls: 0,
                    exact_p50_ms: None,
                    exact_p95_ms: None,
                }),
                ..ToolTotals::ZERO
            },
        ),
    ]
}

fn expected_findings() -> [Finding; 2] {
    let nested = || ThreadId::Subagent("agent-2".to_owned());
    let involved = |thread, id: &str, time| Involved {
        thread,
        id: id.to_owned(),
        occurred_at: noon(time),
    };
    let finding = |thread, evidence, involved: Vec<Involved>| Finding {
        session: SessionKey {
            agent_type: AGENT.to_owned(),
            id: SESSION.to_owned(),
        },
        thread,
        evidence,
        first_at: involved[0].occurred_at,
        last_at: involved[involved.len() - 1].occurred_at,
        involved,
        avoidable_nanodollars: None,
    };
    let pressure = Evidence::ContextPressure {
        compactions: 2,
        in_subagents: 1,
        largest_tokens_before: Some(1_200),
    };
    let slow = Evidence::SlowTool {
        tool: "Shell".to_owned(),
        descriptor: Some("cargo build".to_owned()),
        calls: 1,
        longest_ms: minutes(14),
        total_ms: minutes(14),
    };
    let compactions = vec![
        involved(ThreadId::Main, "compaction-1", "12:11"),
        involved(nested(), "compaction-2", "12:22"),
    ];
    [
        finding(None, pressure, compactions),
        finding(Some(nested()), slow, vec![involved(nested(), "long", "12:06")]),
    ]
}

#[test]
fn every_number_of_a_small_session_is_right() {
    let (fixture, replica) = copy_of([small_session()]);

    let session = detail(&fixture, SESSION);

    let summary = SessionRow {
        session: SessionKey {
            agent_type: AGENT.to_owned(),
            id: SESSION.to_owned(),
        },
        title: Some("Fix the till".to_owned()),
        project: Some(project("shop")),
        started_at: Some(noon("12:00")),
        branches: vec!["main".to_owned(), "till".to_owned()],
        // 12:00 to 12:22, 12:30 to 12:32 and 12:40 to 12:41
        active_ms: minutes(22 + 2 + 1),
        usage: used(363 + 20 + 5 + 1, 7, 186, 10, 1_000),
        tool_calls: 6,
        failed_tool_calls: 1,
        subagents: 3,
    };
    let expected = SessionDetail {
        summary,
        is_synced: None,
        ended_at: Some(noon("12:41")),
        client_version: Some("2.1".to_owned()),
        transcript: Some(TranscriptLocation {
            source: SOURCES[0].to_owned(),
            path: Path::new("/home/sam/home").join("item-1").display().to_string(),
            expired: false,
        }),
        context_tokens: Some(500),
        combined_subagent_ms: minutes(4 + 18 + 2),
        unattributed_nanodollars: None,
        tools: expected_tools().to_vec(),
        threads: expected_threads().to_vec(),
        findings: FirstOf::new(expected_findings().into_iter()),
    };
    assert_eq!(session, expected);
    assert_adds_up(&session, &sessions(&replica, all_time()).rows[0]);

    let shares = session.threads.iter().map(|thread| {
        let usage = &session.summary.usage;
        (
            thread.share_of_cost(usage).unwrap(),
            thread.share_of_tokens(usage).unwrap(),
        )
    });
    let expected = [(388, 1_195), (25, 15), (5, 5), (1, 1)];
    let expected = expected.map(|(cost, tokens)| (f64::from(cost) / 389.0, f64::from(tokens) / 1_196.0));
    assert_eq!(shares.collect::<Vec<_>>(), expected);
}

/// It has more calls than are listed.
#[test]
fn even_a_huge_session_fits_into_an_answer() {
    const AGENTS: usize = 500;
    const MESSAGES: usize = 60;
    let path = format!("/home/sam/{}", "orchard/".repeat(12));
    let mut everything = batch("item-1");
    everything.sessions = vec![session(SESSION, Some("shop"))];
    for number in 0..AGENTS {
        let key = agent(SESSION, &format!("a0b1c2d3e4f5{number:05}"));
        everything.threads.push(subagent(key.clone(), Some("general-purpose")));
        for index in 0..MESSAGES {
            let id = format!("msg_01AbCdEfGhIjKlMnOp{number:03}{index:03}");
            let mut message = wrote(&id, key.clone(), "12:00", "12:01", vec![call("model-a", 1, 1)]);
            message.occurred_at += index as i64;
            message.context_tokens = Some(123_456);
            let call = shell(&format!("toolu_01AbCdEfGhIjKlMnOp{number:03}{index:03}"), "12:00");
            message.tool_calls = vec![ToolCall {
                descriptor: Some(format!("{path}{number}-{index}.rs")),
                ..call
            }];
            everything.messages.push(message);
        }
    }
    everything.tool_results = (0..AGENTS)
        .flat_map(|number| (0..MESSAGES).map(move |index| (number, index)))
        .map(|(number, index)| {
            let id = format!("toolu_01AbCdEfGhIjKlMnOp{number:03}{index:03}");
            ended(&id, "12:01", Outcome::Succeeded, Some(1_000))
        })
        .collect();
    let fixture = fixture([everything]);

    let session = detail(&fixture, SESSION);

    assert_eq!(session.summary.tool_calls, (AGENTS * MESSAGES) as u64);
    let ids = session.threads.iter().flat_map(|thread| &thread.tool_calls);
    let ids: HashSet<_> = ids.map(|call| &call.id).collect();
    assert_eq!(ids.len(), MOST_LISTED_CALLS);
    for thread in &session.threads {
        let calls = thread.tool_calls.len() as u64 + thread.unlisted_tool_calls;
        assert_eq!(calls, MESSAGES as u64);
    }
    assert!(Frame::new(&session).is_ok());
}
