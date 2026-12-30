//! The made-up sessions that are running.

use lustrum_model::{
    Cost, FirstOf, LiveSession, LiveSessionUpdate, LiveState, LiveUpdate, ThreadAtWork, ThreadId, Timestamp,
    ToolCallDetail,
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
        summary: session(made, now - 3_600_000 + place, now),
        events: Vec::new(),
        replaces_events: true,
    });
    LiveUpdate {
        sessions: sessions.collect(),
        ended: Vec::new(),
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
