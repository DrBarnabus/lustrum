//! The made-up sessions that are running.

use lustrum_model::{
    CompactionDetail, Cost, FirstOf, LiveEvent, LiveEventKind, LiveSession, LiveSessionUpdate, LiveState, LiveUpdate,
    Outcome, StartedBy, ThreadAtWork, ThreadId, Timestamp, Tokens, ToolCallDetail, TurnDetail, Usage,
};

/// Title, project, state, seconds of the current call, its descriptor, subagents, thousands of tokens and cents.
type Made = (
    &'static str,
    &'static str,
    Option<LiveState>,
    Option<(i64, &'static str)>,
    u64,
    u64,
    u64,
);

#[rustfmt::skip]
const NINE: [Made; 9] = [
    ("Fix pairing on slow networks", "lantern-api", Some(LiveState::Waiting), Some((40, "git push")), 0, 64, 317),
    ("Import buoy readings in batches", "tidewater", Some(LiveState::Busy), Some((72, "cargo test")), 2, 112, 684),
    ("Preview the tide chart", "tidewater", Some(LiveState::Background), None, 0, 39, 93),
    ("Sort the stations by name", "tidewater", Some(LiveState::Waiting), None, 0, 52, 142),
    ("Read the old station files", "tidewater", Some(LiveState::Busy), Some((125, "cargo build")), 0, 29, 58),
    ("Check the handbook for dead links", "harbour-docs", Some(LiveState::Busy), None, 5, 88, 1120),
    ("Translate the handbook", "harbour-docs", Some(LiveState::Busy), None, 14, 142, 2648),
    ("Plan the next release", "lantern-api", Some(LiveState::Idle), None, 0, 73, 205),
    ("Explain the pairing protocol", "lantern-api", None, None, 0, 24, 31),
];

/// Three of them, unless an argument asks for others.
pub fn update(is_given: impl Fn(&str) -> bool, now: Timestamp) -> LiveUpdate {
    let sessions: Vec<_> = if is_given("nobody") {
        Vec::new()
    } else if is_given("one") {
        NINE.into_iter().skip(1).take(1).collect()
    } else if is_given("one-waiting") {
        NINE.into_iter().take(1).collect()
    } else if is_given("nine") {
        NINE.to_vec()
    } else {
        NINE.into_iter().take(3).collect()
    };
    let sessions = sessions.into_iter().zip(1..).map(|(made, place)| LiveSessionUpdate {
        events: events(now, made.3),
        summary: session(made, now - 3_600_000 + place, now),
        replaces_events: true,
    });
    LiveUpdate {
        sessions: sessions.collect(),
        ended: Vec::new(),
    }
}

/// What the first of them does next.
pub fn more(now: Timestamp) -> LiveUpdate {
    let calls = (0..7).map(|number| {
        let started_at = now - 7000 + number * 1000;
        let call = ToolCallDetail {
            id: format!("toolu_later_{number}"),
            tool: "Read".to_owned(),
            ended_at: Some(started_at + 90),
            outcome: Some(Outcome::Succeeded),
            ..open_call("import/queue.rs", started_at)
        };
        event(MAIN, LiveEventKind::ToolCall(call))
    });
    let [first, ..] = NINE;
    LiveUpdate {
        sessions: vec![LiveSessionUpdate {
            summary: session(first, now - 3_600_000 + 1, now),
            events: calls.collect(),
            replaces_events: false,
        }],
        ended: Vec::new(),
    }
}

pub fn end_of_first(running: &LiveUpdate) -> LiveUpdate {
    let first = running.sessions.first();
    LiveUpdate {
        sessions: Vec::new(),
        ended: first.map(|first| first.summary.session.clone()).into_iter().collect(),
    }
}

fn session(made: Made, started_at: Timestamp, now: Timestamp) -> LiveSession {
    let (title, project, state, call, active_subagents, thousands, cents) = made;
    LiveSession {
        session: super::session(title),
        sources: vec!["windows".to_owned()],
        state,
        title: Some(title.to_owned()),
        project: Some(super::project(project)),
        started_at: Some(started_at),
        model: Some("claude-opus-5-6".to_owned()),
        cost: Some(Cost {
            nanodollars: Some(cents * 10_000_000),
            unpriced_tokens: 0,
        }),
        context_tokens: Some(thousands * 1000),
        active_subagents,
        at_work: at_work(state, call, active_subagents, now),
    }
}

fn at_work(
    state: Option<LiveState>,
    call: Option<(i64, &str)>,
    subagents: u64,
    now: Timestamp,
) -> FirstOf<ThreadAtWork> {
    let main = matches!(state, Some(LiveState::Busy | LiveState::Waiting)).then(|| ThreadAtWork {
        thread: ThreadId::Main,
        subagent_type: None,
        open_call: call.map(|(seconds, descriptor)| open_call(descriptor, now - seconds * 1000)),
    });
    let subagents = (0..subagents).map(|number| ThreadAtWork {
        thread: ThreadId::Subagent(format!("made-up-{number}")),
        subagent_type: Some("general-purpose".to_owned()),
        open_call: (number % 3 == 0).then(|| open_call("cargo check", now - 2000)),
    });
    let all: Vec<_> = main.into_iter().chain(subagents).collect();
    FirstOf::new(all.into_iter())
}

fn open_call(descriptor: &str, started_at: Timestamp) -> ToolCallDetail {
    ToolCallDetail {
        id: "toolu_made_up".to_owned(),
        tool: "Bash".to_owned(),
        descriptor: Some(descriptor.to_owned()),
        started_at,
        has_exact_start: true,
        ended_at: None,
        outcome: None,
        input_bytes: None,
        result_bytes: None,
    }
}

const MAIN: &str = "";
const WORKER: &str = "general-purpose";
const EXPLORER: &str = "Explore";

/// Seconds before now, thread, tool, descriptor, milliseconds and whether it failed.
#[rustfmt::skip]
const CALLS: [(i64, &str, &str, &str, i64, bool); 16] = [
    (412, MAIN, "Edit", "import/batch.rs", 210, false),
    (403, MAIN, "Bash", "cargo test", 41_200, false),
    (240, EXPLORER, "Grep", "", 600, false),
    (233, WORKER, "Read", "docs/buoys.md", 110, false),
    (228, WORKER, "mcp__tidewater__list_stations", "", 1_340, false),
    (204, WORKER, "Edit", "import/csv.rs", 200, false),
    (182, MAIN, "Read", "import/queue.rs", 90, false),
    (160, WORKER, "Read", "crates/tidewater-import/src/readers/quarterly/station_register.rs", 120, false),
    (146, MAIN, "Edit", "import/queue.rs", 310, false),
    (139, WORKER, "Bash", "cargo test", 38_600, true),
    (120, WORKER, "Bash", "cargo check", 14_100, false),
    (100, MAIN, "WebFetch", "tides.example", 2_310, false),
    (90, MAIN, "TodoWrite", "", 20, false),
    (34, WORKER, "Read", "import/csv.rs", 100, false),
    (14, WORKER, "Edit", "import/csv.rs", 220, false),
    (8, MAIN, "Glob", "", 40, false),
];

fn events(now: Timestamp, open: Option<(i64, &str)>) -> Vec<LiveEvent> {
    let at = |seconds: i64| now - seconds * 1000;
    let mut events: Vec<_> = CALLS
        .into_iter()
        .zip(1..)
        .map(|((seconds, thread, tool, descriptor, took, has_failed), number)| {
            let call = ToolCallDetail {
                id: format!("toolu_{number}"),
                tool: tool.to_owned(),
                descriptor: Some(descriptor.to_owned()).filter(|text| !text.is_empty()),
                ended_at: Some(at(seconds) + took),
                outcome: Some(if has_failed {
                    Outcome::Failed
                } else {
                    Outcome::Succeeded
                }),
                ..open_call("", at(seconds))
            };
            event(thread, LiveEventKind::ToolCall(call))
        })
        .collect();
    events.push(event(
        MAIN,
        LiveEventKind::Compaction(CompactionDetail {
            id: "compaction".to_owned(),
            occurred_at: at(354),
            triggered_by: Some("auto".to_owned()),
            tokens_before: Some(163_000),
            tokens_after: Some(27_000),
            duration_ms: Some(36_000),
        }),
    ));
    let turn = |id: &str, from: i64, until: i64| {
        let turn = TurnDetail {
            id: id.to_owned(),
            started_by: Some(StartedBy::Person),
            started_at: Some(at(from)),
            ended_at: Some(at(until)),
            usage: Usage {
                cost: Cost {
                    nanodollars: None,
                    unpriced_tokens: 0,
                },
                tokens: Tokens::default(),
            },
        };
        event(MAIN, LiveEventKind::Turn(turn))
    };
    events.extend([turn("one", 430, 300), turn("two", 264, 8)]);
    for (thread, seconds) in [(WORKER, 252), (EXPLORER, 251)] {
        let started_at = at(seconds);
        events.push(event(thread, LiveEventKind::SubagentStarted { started_at }));
    }
    let (started_at, ended_at) = (Some(at(251)), at(154));
    events.push(event(EXPLORER, LiveEventKind::SubagentEnded { started_at, ended_at }));
    events.extend(
        open.map(|(seconds, descriptor)| event(MAIN, LiveEventKind::ToolCall(open_call(descriptor, at(seconds))))),
    );
    events.sort_by_key(LiveEvent::began_at);
    events
}

fn event(thread: &str, event: LiveEventKind) -> LiveEvent {
    let subagent = Some(thread.to_owned()).filter(|thread| !thread.is_empty());
    LiveEvent {
        thread: subagent.clone().map_or(ThreadId::Main, ThreadId::Subagent),
        subagent_type: subagent,
        event,
    }
}
