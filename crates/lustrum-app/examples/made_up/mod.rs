//! Made-up sessions, for pictures, measurements and tests.
#![allow(dead_code, reason = "each of those uses only some of it")]
#![allow(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "nothing here depends on what a user has"
)]

use std::ops::Range;

use lustrum_model::{
    CLAUDE_CODE, CompactionDetail, ContextSize, Cost, Evidence, Finding, FirstOf, Involved, Outcome, Project,
    ResultSizes, SessionDetail, SessionKey, SessionRow, StartedBy, ThreadDetail, ThreadId, TimeSpan, Timestamp, Tokens,
    Tool, ToolCallDetail, ToolKind, ToolRow, ToolTime, ToolTotals, TranscriptLocation, TurnDetail, Usage,
};
use rand_xoshiro::{
    Xoshiro256PlusPlus,
    rand_core::{Rng as _, SeedableRng},
};

pub const SECOND: i64 = 1000;
pub const MINUTE: i64 = 60 * SECOND;
pub const HOUR: i64 = 60 * MINUTE;
const CENT: u64 = 10_000_000;

const OPUS: &str = "claude-opus-5-6";
const SONNET: &str = "claude-sonnet-5-6";
const HAIKU: &str = "claude-haiku-5-5";

/// 22 December 2026, 14:00 UTC.
pub const AFTERNOON: Timestamp = 1_797_948_000_000;

pub struct Random(Xoshiro256PlusPlus);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(Xoshiro256PlusPlus::seed_from_u64(seed))
    }

    pub fn within(&mut self, range: Range<i64>) -> i64 {
        let length = (range.end - range.start).max(1);
        range.start + (self.0.next_u64() % length.unsigned_abs()) as i64
    }

    pub fn is_one_in(&mut self, number: i64) -> bool {
        self.within(0..number) == 0
    }
}

pub fn usage(nanodollars: Option<u64>) -> Usage {
    Usage {
        cost: Cost {
            nanodollars,
            unpriced_tokens: 0,
        },
        tokens: Tokens::default(),
    }
}

pub fn call(id: impl Into<String>, tool: &str, time: Range<Timestamp>) -> ToolCallDetail {
    ToolCallDetail {
        id: id.into(),
        tool: tool.to_owned(),
        descriptor: None,
        started_at: time.start,
        has_exact_start: true,
        ended_at: Some(time.end),
        outcome: Some(Outcome::Succeeded),
        input_bytes: Some(112),
        result_bytes: Some(18_000),
    }
}

pub fn failed(call: ToolCallDetail) -> ToolCallDetail {
    ToolCallDetail {
        outcome: Some(Outcome::Failed),
        ..call
    }
}

pub fn unfinished(call: ToolCallDetail) -> ToolCallDetail {
    ToolCallDetail {
        outcome: None,
        ended_at: None,
        result_bytes: None,
        ..call
    }
}

pub fn thread(thread: ThreadId) -> ThreadDetail {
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

pub fn main_thread(calls: Vec<ToolCallDetail>) -> ThreadDetail {
    let mut main = with_calls(thread(ThreadId::Main), calls);
    if let Some((started_at, ended_at)) = main.started_at.zip(main.ended_at) {
        main.turns = vec![turn(started_at..ended_at)];
    }
    main
}

pub fn subagent(id: &str, subagent_type: &str, calls: Vec<ToolCallDetail>) -> ThreadDetail {
    ThreadDetail {
        subagent_type: Some(subagent_type.to_owned()),
        parent: Some(ThreadId::Main),
        ..with_calls(thread(ThreadId::Subagent(id.to_owned())), calls)
    }
}

fn with_calls(thread: ThreadDetail, calls: Vec<ToolCallDetail>) -> ThreadDetail {
    let started_at = calls.iter().map(|call| call.started_at).min();
    let ended_at = calls.iter().map(|call| call.ended_at.unwrap_or(call.started_at)).max();
    let thread = ThreadDetail {
        started_at,
        ended_at,
        tool_calls: calls,
        ..thread
    };
    let time = started_at.zip(ended_at).map(|(start, end)| start..end);
    working(thread, time.as_slice())
}

pub fn working(thread: ThreadDetail, times: &[Range<Timestamp>]) -> ThreadDetail {
    let times = times.iter().filter(|time| !time.is_empty());
    ThreadDetail {
        active_ms: times.clone().map(|time| (time.end - time.start) as u64).sum(),
        worked: times
            .map(|time| TimeSpan {
                start: time.start,
                end: time.end,
            })
            .collect(),
        ..thread
    }
}

fn with_a_wait(times: &[Range<Timestamp>], wait: Range<Timestamp>) -> Vec<Range<Timestamp>> {
    let around = times.iter().flat_map(|time| {
        if time.contains(&wait.start) {
            vec![time.start..wait.start, wait.end..time.end]
        } else {
            vec![time.clone()]
        }
    });
    around.collect()
}

pub fn turn(time: Range<Timestamp>) -> TurnDetail {
    TurnDetail {
        id: format!("turn-{}", time.start),
        started_by: Some(StartedBy::Person),
        started_at: Some(time.start),
        ended_at: Some(time.end),
        usage: Usage::ZERO,
    }
}

pub fn compaction(id: &str, occurred_at: Timestamp, before: u64, after: u64) -> CompactionDetail {
    CompactionDetail {
        id: id.to_owned(),
        occurred_at,
        triggered_by: Some("auto".to_owned()),
        tokens_before: Some(before),
        tokens_after: Some(after),
        duration_ms: Some(38_000),
    }
}

pub fn session(threads: Vec<ThreadDetail>) -> SessionDetail {
    let costs = threads.iter().filter_map(|thread| thread.usage.cost.nanodollars);
    let calls: Vec<_> = threads.iter().flat_map(|thread| &thread.tool_calls).collect();
    let tools = [
        ("Bash", ToolKind::Shell),
        ("Read", ToolKind::FileRead),
        ("Edit", ToolKind::FileEdit),
        ("Agent", ToolKind::Subagent),
    ];
    SessionDetail {
        summary: SessionRow {
            session: SessionKey {
                agent_type: CLAUDE_CODE.to_owned(),
                id: "made-up".to_owned(),
            },
            title: Some("Move the tide tables to the new importer".to_owned()),
            project: None,
            started_at: threads.iter().filter_map(|thread| thread.started_at).min(),
            branches: vec!["feat/tide-importer".to_owned()],
            active_ms: 0,
            usage: usage(Some(costs.sum())),
            tool_calls: calls.len() as u64,
            failed_tool_calls: calls
                .iter()
                .filter(|call| call.outcome == Some(Outcome::Failed))
                .count() as u64,
            subagents: threads.len().saturating_sub(1) as u64,
        },
        is_synced: None,
        ended_at: threads.iter().filter_map(|thread| thread.ended_at).max(),
        client_version: Some("2.1.354".to_owned()),
        transcript: None,
        context_tokens: None,
        combined_subagent_ms: 0,
        unattributed_nanodollars: None,
        tools: tools
            .map(|(name, kind)| ToolRow {
                tool: Tool {
                    name: name.to_owned(),
                    kind,
                    mcp_server: None,
                },
                totals: ToolTotals::ZERO,
            })
            .to_vec(),
        threads,
        findings: FirstOf {
            total: 0,
            first: Vec::new(),
        },
    }
}

struct Work {
    distance: Range<i64>,
    one_fails_in: i64,
}

impl Work {
    fn calls(&self, name: &str, times: &[Range<Timestamp>], random: &mut Random) -> Vec<ToolCallDetail> {
        let mut calls = Vec::new();
        for time in times {
            let mut at = time.start + random.within(0..self.distance.start);
            while at < time.end {
                let length = if random.is_one_in(9) {
                    random.within(SECOND..self.distance.end)
                } else {
                    random.within(80..900)
                };
                let kinds = [
                    ("Read", "src/tides/importer.rs"),
                    ("Bash", "git status"),
                    ("Edit", "src/tides/tables.rs"),
                ];
                let (tool, descriptor) = kinds[random.within(0..3) as usize];
                let end = (at + length).min(time.end);
                let made_up = ToolCallDetail {
                    descriptor: Some(descriptor.to_owned()),
                    ..call(format!("{name}-{}", calls.len()), tool, at..end)
                };
                calls.push(if random.is_one_in(self.one_fails_in) {
                    failed(made_up)
                } else {
                    made_up
                });
                at = end + random.within(self.distance.clone());
            }
        }
        calls
    }
}

fn context(times: &[Range<Timestamp>], compactions: &[CompactionDetail], random: &mut Random) -> Vec<ContextSize> {
    let mut sizes = Vec::new();
    let mut from = (times[0].start, 20_000);
    let ends = compactions
        .iter()
        .map(|compaction| (compaction.occurred_at, compaction.tokens_before));
    let ends = ends.chain([(times[times.len() - 1].end, Some(110_000))]);
    for (index, (end, before)) in ends.enumerate() {
        let (start, low) = from;
        let high = before.unwrap_or(150_000);
        let mut at = start;
        while at < end {
            if times.iter().any(|time| time.contains(&at)) {
                let share = (at - start) as f64 / (end - start) as f64;
                sizes.push(ContextSize {
                    occurred_at: at,
                    tokens: low + ((high - low) as f64 * share) as u64,
                });
            }
            at += random.within(8 * SECOND..28 * SECOND);
        }
        let after = compactions.get(index).and_then(|compaction| compaction.tokens_after);
        from = (end + 38 * SECOND, after.unwrap_or(0));
    }
    sizes
}

fn at(clock: (i64, i64, i64)) -> Timestamp {
    let (hours, minutes, seconds) = clock;
    AFTERNOON + (hours - 14) * HOUR + minutes * MINUTE + seconds * SECOND
}

pub fn afternoon() -> SessionDetail {
    let mut random = Random::new(1);
    let turns = [
        at((14, 2, 50))..at((14, 17, 45)),
        at((14, 19, 5))..at((14, 36, 50)),
        at((14, 38, 0))..at((14, 49, 30)),
        at((14, 50, 35))..at((14, 56, 55)),
    ];
    let work = Work {
        distance: 9 * SECOND..22 * SECOND,
        one_fails_in: 90,
    };
    let special = [
        (at((14, 23, 9)), 168 * SECOND, "cargo build", false),
        (at((14, 31, 2)), 39 * SECOND, "cargo test", true),
        (at((14, 33, 12)), 47 * SECOND + 200, "cargo test", true),
        (at((14, 34, 50)), 45 * SECOND, "cargo test", true),
        (at((14, 47, 20)), 51 * SECOND, "cargo test", false),
    ];
    let worked = with_a_wait(&turns, at((14, 9, 0))..at((14, 10, 40)));
    let worked = with_a_wait(&worked, at((14, 41, 50))..at((14, 43, 20)));
    let mut calls = work.calls("main", &worked, &mut random);
    calls.retain(|call| {
        special
            .iter()
            .all(|(start, length, ..)| call.started_at > start + length || call.ended_at < Some(*start))
    });
    for (index, (start, length, descriptor, has_failed)) in special.into_iter().enumerate() {
        let made_up = ToolCallDetail {
            descriptor: Some(descriptor.to_owned()),
            ..call(format!("special-{index}"), "Bash", start..start + length)
        };
        calls.push(if has_failed { failed(made_up) } else { made_up });
    }
    calls.sort_by_key(|call| call.started_at);
    let compactions = vec![
        compaction("first", at((14, 29, 37)), 168_000, 24_000),
        compaction("second", at((14, 48, 48)), 162_000, 26_000),
    ];
    let main = ThreadDetail {
        model: Some(OPUS.to_owned()),
        usage: usage(Some(711 * CENT)),
        usage_with_subagents: usage(Some(1072 * CENT)),
        turns: turns.iter().cloned().map(turn).collect(),
        context_over_time: context(&turns, &compactions, &mut random),
        compactions,
        ..working(with_calls(thread(ThreadId::Main), calls), &worked)
    };
    let mut threads = vec![main];
    let subagents = [
        ("Explore", HAIKU, at((14, 4, 0))..at((14, 8, 30)), 3),
        ("Explore", HAIKU, at((14, 4, 4))..at((14, 7, 10)), 2),
        ("general-purpose", SONNET, at((14, 20, 10))..at((14, 28, 20)), 85),
        ("general-purpose", SONNET, at((14, 20, 15))..at((14, 34, 5)), 146),
        ("code-reviewer", OPUS, at((14, 39, 30))..at((14, 45, 40)), 125),
    ];
    for (index, (subagent_type, model, time, cents)) in subagents.into_iter().enumerate() {
        threads.push(made_up_subagent(
            index,
            subagent_type,
            model,
            time,
            cents,
            40,
            &mut random,
        ));
    }
    session(threads)
}

fn made_up_subagent(
    index: usize,
    subagent_type: &str,
    model: &str,
    time: Range<Timestamp>,
    cents: u64,
    one_fails_in: i64,
    random: &mut Random,
) -> ThreadDetail {
    let work = Work {
        distance: 5 * SECOND..18 * SECOND,
        one_fails_in,
    };
    let id = format!("subagent-{index}");
    let mut worked = vec![time.clone()];
    if index.is_multiple_of(3) {
        let eighth = (time.end - time.start) / 8;
        worked = with_a_wait(&worked, time.start + 4 * eighth..time.start + 5 * eighth);
    }
    let calls = work.calls(&id, &worked, random);
    ThreadDetail {
        model: Some(model.to_owned()),
        started_at: Some(time.start),
        ended_at: Some(time.end),
        usage: usage(Some(cents * CENT)),
        usage_with_subagents: usage(Some(cents * CENT)),
        ..working(subagent(&id, subagent_type, calls), &worked)
    }
}

pub fn running() -> (SessionDetail, Timestamp) {
    let now = AFTERNOON + 20 * MINUTE;
    let named = |id: &str, tool: &str, descriptor: &str, seconds: Range<i64>| {
        let time = AFTERNOON + seconds.start * SECOND..AFTERNOON + seconds.end * SECOND;
        ToolCallDetail {
            descriptor: Some(descriptor.to_owned()),
            ..call(id, tool, time)
        }
    };
    let short = |from: i64, number: i64| {
        let start = from + number * 30;
        named(
            &format!("short-{start}"),
            "Read",
            "src/tides/importer.rs",
            start..start + 9,
        )
    };
    let denied = ToolCallDetail {
        outcome: Some(Outcome::Denied),
        ..named("denied", "Bash", "git push", 590..590)
    };
    let mut calls = vec![
        named("agent", "Agent", "Explore", 8..11),
        named("build", "Bash", "cargo build", 60..400),
        named("status", "Bash", "git status", 160..240),
        failed(named("test", "Bash", "cargo test", 430..560)),
        failed(named("lint", "Bash", "cargo clippy", 470..500)),
        denied,
        unfinished(named("open", "Bash", "cargo bench", 700..700)),
    ];
    calls.extend((0..10).map(|number| short(860, number)));
    let worked = [AFTERNOON..AFTERNOON + 565 * SECOND, AFTERNOON + 590 * SECOND..now];
    let main = ThreadDetail {
        model: Some(OPUS.to_owned()),
        usage: usage(Some(240 * CENT)),
        turns: vec![turn(AFTERNOON..now)],
        ..working(with_calls(thread(ThreadId::Main), calls), &worked)
    };
    let stopped = ThreadDetail {
        model: Some(HAIKU.to_owned()),
        usage: usage(Some(CENT)),
        ..subagent("stopped", "Explore", (0..8).map(|number| short(11, number)).collect())
    };
    (session(vec![main, stopped]), now)
}

pub fn many_subagents() -> SessionDetail {
    let mut random = Random::new(2);
    let turns = [
        at((9, 13, 0))..at((9, 58, 0)),
        at((10, 4, 0))..at((11, 21, 0)),
        at((11, 26, 30))..at((12, 39, 0)),
    ];
    let work = Work {
        distance: 6 * SECOND..24 * SECOND,
        one_fails_in: 110,
    };
    let compactions = vec![
        compaction("first", at((9, 57, 50)), 171_000, 23_000),
        compaction("second", at((11, 14, 0)), 169_000, 26_000),
    ];
    let worked = with_a_wait(&turns, at((10, 34, 0))..at((10, 38, 0)));
    let main = ThreadDetail {
        model: Some(OPUS.to_owned()),
        usage: usage(Some(1844 * CENT)),
        usage_with_subagents: usage(Some(3572 * CENT)),
        turns: turns.iter().cloned().map(turn).collect(),
        context_over_time: context(&turns, &compactions, &mut random),
        compactions,
        ..working(
            with_calls(thread(ThreadId::Main), work.calls("main", &worked, &mut random)),
            &worked,
        )
    };
    let groups = [
        ("general-purpose", SONNET, at((9, 30, 0)), 4, 62),
        ("general-purpose", SONNET, at((10, 17, 0)), 7, 62),
        ("general-purpose", SONNET, at((11, 41, 0)), 5, 62),
        ("general-purpose", SONNET, at((12, 15, 0)), 2, 62),
        ("code-reviewer", OPUS, at((11, 2, 0)), 3, 93),
        ("code-reviewer", OPUS, at((12, 22, 0)), 3, 93),
        ("Explore", HAIKU, at((9, 17, 0)), 9, 2),
        ("Explore", HAIKU, at((10, 8, 0)), 6, 2),
        ("Explore", HAIKU, at((11, 29, 0)), 7, 2),
        ("Explore", HAIKU, at((12, 2, 0)), 4, 2),
        ("test-runner", HAIKU, at((9, 49, 0)), 2, 1),
        ("test-runner", HAIKU, at((10, 43, 0)), 4, 1),
        ("test-runner", HAIKU, at((12, 4, 0)), 4, 1),
    ];
    let mut threads = vec![main];
    for (subagent_type, model, from, count, cents) in groups {
        for number in 0..count {
            let start = from + number * random.within(20 * SECOND..100 * SECOND);
            let time = start..start + random.within(5 * MINUTE..13 * MINUTE);
            let index = threads.len();
            threads.push(made_up_subagent(
                index,
                subagent_type,
                model,
                time,
                cents,
                60,
                &mut random,
            ));
        }
    }
    threads[1..].sort_by_key(|thread| thread.started_at);
    session(threads)
}

pub fn largest() -> SessionDetail {
    const MOST_LISTED: usize = 20_000;
    let mut random = Random::new(3);
    let start = at((8, 0, 0));
    let whole = start..start + 14 * HOUR;
    let turns: Vec<_> = (0..56)
        .map(|turn| start + turn * 15 * MINUTE..start + (turn + 1) * 15 * MINUTE - 40 * SECOND)
        .collect();
    let compactions: Vec<_> = (1..28)
        .map(|number| {
            compaction(
                &format!("compaction-{number}"),
                start + number * 30 * MINUTE,
                168_000,
                24_000,
            )
        })
        .collect();
    let dense = Work {
        distance: SECOND..12 * SECOND,
        one_fails_in: 60,
    };
    let mut threads = vec![ThreadDetail {
        model: Some(OPUS.to_owned()),
        usage: usage(Some(20_000 * CENT)),
        turns: turns.iter().cloned().map(turn).collect(),
        context_over_time: context(&turns, &compactions, &mut random),
        compactions,
        unlisted_tool_calls: 1234,
        ..working(
            with_calls(thread(ThreadId::Main), dense.calls("main", &turns, &mut random)),
            &turns,
        )
    }];
    let types = [
        ("general-purpose", SONNET),
        ("Explore", HAIKU),
        ("code-reviewer", OPUS),
        ("test-runner", HAIKU),
    ];
    for index in 0..100 {
        let (subagent_type, model) = types[index % types.len()];
        let begins = random.within(whole.start..whole.end - 40 * MINUTE);
        let time = begins..begins + random.within(15 * MINUTE..40 * MINUTE);
        threads.push(made_up_subagent(index, subagent_type, model, time, 40, 60, &mut random));
    }
    threads[1..].sort_by_key(|thread| thread.started_at);
    let count = |threads: &[ThreadDetail]| threads.iter().map(|thread| thread.tool_calls.len()).sum::<usize>();
    let missing = MOST_LISTED
        .checked_sub(count(&threads))
        .expect("fewer calls than can be listed");
    let more = (0..missing).map(|number| {
        let began = random.within(whole.clone());
        call(format!("more-{number}"), "Read", began..began + 200)
    });
    let more: Vec<_> = more.collect();
    let main = &mut threads[0];
    main.tool_calls.extend(more);
    main.tool_calls.sort_by_key(|call| call.started_at);
    assert_eq!(count(&threads), MOST_LISTED);
    session(threads)
}

fn tool_row(name: &str, kind: ToolKind, calls: u64, failed: u64, milliseconds: [u64; 3], bytes: u64) -> ToolRow {
    let [p50_ms, p95_ms, total_ms] = milliseconds;
    ToolRow {
        tool: Tool {
            name: name.to_owned(),
            kind,
            mcp_server: None,
        },
        totals: ToolTotals {
            calls,
            succeeded: calls - failed,
            failed,
            denied: 0,
            time: Some(ToolTime {
                total_ms,
                p50_ms,
                p95_ms,
                exactly_timed_calls: calls,
                exact_p50_ms: Some(p50_ms),
                exact_p95_ms: Some(p95_ms),
            }),
            results: Some(ResultSizes {
                total_bytes: bytes,
                largest_bytes: bytes / 4,
            }),
        },
    }
}

fn finding(session: &SessionDetail, evidence: Evidence, times: &[Timestamp], avoidable_cents: Option<u64>) -> Finding {
    let involved = times.iter().map(|at| {
        let calls = &session.threads[0].tool_calls;
        let call = calls.iter().find(|call| call.started_at == *at);
        let compaction = session.threads[0]
            .compactions
            .iter()
            .find(|compaction| compaction.occurred_at == *at);
        let id = call
            .map(|call| &call.id)
            .or(compaction.map(|compaction| &compaction.id));
        Involved {
            thread: ThreadId::Main,
            id: id.map_or_else(|| "message".to_owned(), Clone::clone),
            occurred_at: *at,
        }
    });
    let whole_session = matches!(evidence, Evidence::ContextPressure { .. });
    Finding {
        session: session.summary.session.clone(),
        thread: (!whole_session).then_some(ThreadId::Main),
        evidence,
        first_at: times[0],
        last_at: times[times.len() - 1],
        involved: involved.collect(),
        avoidable_nanodollars: avoidable_cents.map(|cents| cents * CENT),
    }
}

fn found(findings: Vec<Finding>) -> FirstOf<Finding> {
    FirstOf {
        total: findings.len() as u64,
        first: findings,
    }
}

fn project(name: &str) -> Project {
    Project {
        root_path: format!("/home/dev/{name}"),
        host: None,
        display_name: name.to_owned(),
    }
}

fn tokens(total: u64, cache_hit_per_mille: u64) -> Tokens {
    let output = total / 100;
    let cache_read = (total - output) * cache_hit_per_mille / 1000;
    Tokens {
        input: total - output - cache_read,
        output,
        cache_read,
        ..Tokens::default()
    }
}

fn latest_context(session: &SessionDetail) -> Option<u64> {
    let main = session.threads.first()?;
    main.context_over_time.last().map(|size| size.tokens)
}

/// [`afternoon`] with the numbers that its page shows.
pub fn afternoon_page() -> SessionDetail {
    let mut session = afternoon();
    session.summary.project = Some(project("tidewater"));
    session.summary.started_at = Some(at((14, 2, 5)));
    session.ended_at = Some(at((14, 57, 15)));
    session.summary.active_ms = 3_085_000;
    session.summary.usage.tokens = tokens(28_700_000, 964);
    session.summary.tool_calls = 395;
    session.summary.failed_tool_calls = 9;
    session.combined_subagent_ms = 2_146_000;
    session.unattributed_nanodollars = Some(29 * CENT as i64);
    session.context_tokens = latest_context(&session);
    session.transcript = Some(TranscriptLocation {
        source: "windows".to_owned(),
        path: "made-up.jsonl".to_owned(),
        expired: false,
    });
    for (thread, active_ms) in session.threads[1..]
        .iter_mut()
        .zip([270_000, 186_000, 490_000, 830_000, 370_000])
    {
        thread.active_ms = active_ms;
    }
    session.tools = vec![
        tool_row("Read", ToolKind::FileRead, 136, 0, [130, 270, 19_500], 1_400_000),
        tool_row("Grep", ToolKind::Search, 88, 0, [370, 820, 35_700], 333_000),
        tool_row("Bash", ToolKind::Shell, 74, 5, [770, 47_200, 701_000], 343_000),
        tool_row("Edit", ToolKind::FileEdit, 59, 4, [180, 370, 11_900], 42_000),
        tool_row("Write", ToolKind::FileEdit, 16, 0, [160, 300, 2_340], 2_600),
        tool_row("Glob", ToolKind::Search, 10, 0, [190, 440, 2_380], 19_000),
        tool_row("TodoWrite", ToolKind::Other, 7, 0, [20, 20, 130], 900),
        tool_row("Agent", ToolKind::Subagent, 5, 0, [100, 100, 500], 1_000),
    ];
    let low_cache = Evidence::LowCacheHit {
        messages: 1,
        cache_read_tokens: 10_000,
        uncached_tokens: 150_000,
        after_5m_lifetime: 1,
        after_1h_lifetime: 0,
    };
    let failures = Evidence::RepeatedFailure {
        tool: "Bash".to_owned(),
        descriptor: Some("cargo test".to_owned()),
        failures: 3,
    };
    let pressure = Evidence::ContextPressure {
        compactions: 2,
        in_subagents: 0,
        largest_tokens_before: Some(168_000),
    };
    let slow = Evidence::SlowTool {
        tool: "Bash".to_owned(),
        descriptor: Some("cargo build".to_owned()),
        calls: 1,
        longest_ms: 168_000,
        total_ms: 168_000,
    };
    session.findings = found(vec![
        finding(&session, low_cache, &[at((14, 38, 0))], Some(68)),
        finding(
            &session,
            failures,
            &[at((14, 31, 2)), at((14, 33, 12)), at((14, 34, 50))],
            None,
        ),
        finding(&session, pressure, &[at((14, 29, 37)), at((14, 48, 48))], None),
        finding(&session, slow, &[at((14, 23, 9))], None),
    ]);
    session
}

/// [`many_subagents`] with the numbers that its page shows.
pub fn many_subagents_page() -> SessionDetail {
    let mut session = many_subagents();
    session.summary.title = Some("Move the handbook to the new page format".to_owned());
    session.summary.project = Some(project("harbour-docs"));
    session.summary.branches = vec!["feat/page-format".to_owned()];
    session.summary.started_at = Some(at((9, 12, 30)));
    session.ended_at = Some(at((12, 39, 30)));
    session.client_version = Some("2.1.355".to_owned());
    session.summary.active_ms = 11_760_000;
    session.summary.usage.tokens = tokens(121_000_000, 965);
    session.combined_subagent_ms = session.threads[1..].iter().map(|thread| thread.active_ms).sum();
    session.context_tokens = latest_context(&session);
    let spawns: Vec<_> = session.threads[1..]
        .iter()
        .filter_map(|agent| agent.started_at)
        .enumerate()
        .map(|(number, at)| call(format!("spawn-{number}"), "Agent", at..at + 100))
        .collect();
    let main = &mut session.threads[0].tool_calls;
    main.extend(spawns);
    main.sort_by_key(|call| call.started_at);
    let calls: Vec<_> = session.threads.iter().flat_map(|thread| &thread.tool_calls).collect();
    let all = ToolTotals::of(calls.iter().copied());
    session.summary.tool_calls = all.calls;
    session.summary.failed_tool_calls = all.failed;
    for row in &mut session.tools {
        row.totals = ToolTotals::of(calls.iter().copied().filter(|call| call.tool == row.tool.name));
    }
    session.tools.sort_by_key(|row| std::cmp::Reverse(row.totals.calls));
    session
}

/// A session of which nothing is known but that it spent some tokens, and whose transcript has expired.
pub fn unknown_page() -> SessionDetail {
    let mut session = session(vec![thread(ThreadId::Main)]);
    session.summary.title = None;
    session.summary.branches.clear();
    session.summary.usage = usage(None);
    session.summary.usage.cost.unpriced_tokens = 12_300;
    session.client_version = None;
    session.tools.clear();
    session.transcript = Some(TranscriptLocation {
        source: "windows".to_owned(),
        path: "made-up.jsonl".to_owned(),
        expired: true,
    });
    session
}

/// [`afternoon_page`] where a model has no price, with a tool of an MCP server.
pub fn unpriced_page() -> SessionDetail {
    let mut session = afternoon_page();
    session.summary.usage.cost = Cost {
        nanodollars: Some(1_040_000_000_000),
        unpriced_tokens: 5_200_000,
    };
    session.unattributed_nanodollars = None;
    if let Some(agent) = session.threads.get_mut(1) {
        agent.usage.cost = Cost {
            nanodollars: Some(1_035_000_000_000),
            ..session.summary.usage.cost
        };
        agent.usage_with_subagents.cost = agent.usage.cost;
    }
    let mut mcp = tool_row(
        "mcp__fruit_bowl__pick_the_ripest",
        ToolKind::Mcp,
        12,
        0,
        [640, 2_100, 9_800],
        51_000,
    );
    mcp.tool.mcp_server = Some("fruit_bowl".to_owned());
    if let Some(time) = &mut mcp.totals.time {
        time.exactly_timed_calls = 7;
    }
    session.tools.insert(3, mcp);
    session
}
