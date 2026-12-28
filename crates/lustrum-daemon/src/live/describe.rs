//! What is shown of a running session, from everything that is stored about it.

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use lustrum_model::{
    LiveEvent, LiveEventKind, LivePicture, LiveSession, LiveState, SessionDetail, SessionKey, ThreadDetail, ThreadId,
    Timestamp, ToolCallDetail, activity::LONGEST_GAP_MS,
};

/// How long a subagent can be waiting for a tool without any other sign of it.
pub const LONGEST_CALL_MS: Timestamp = 60 * 60_000;

/// What the processes that have a session open say about it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Presence {
    /// The names of their sources.
    pub sources: Vec<String>,
    /// If they disagree, that of the one that needs a person before that of one that is busy.
    pub state: Option<LiveState>,
    /// When the first of them began. What was under way before then ended with an earlier process.
    pub since: Option<Timestamp>,
}

/// What the agent said lately that isn't stored.
#[derive(Debug, Default)]
pub struct Marks {
    /// When subagents last finished their work. One has gone on if anything happened in it later.
    pub finished: HashMap<ThreadId, Timestamp>,
    /// Calls whose answer only said that their subagents were launched, and when.
    pub launches: HashMap<String, Timestamp>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Description {
    pub session: LiveSession,
    /// The last ones, in the order they began.
    pub events: Vec<LiveEvent>,
    /// When a subagent counts as no longer active if nothing happens until then.
    pub changes_at: Option<Timestamp>,
}

/// One that nothing is stored about yet.
pub fn describe_unread(session: SessionKey, presence: Presence) -> Description {
    let session = LiveSession {
        session,
        sources: presence.sources,
        state: presence.state,
        title: None,
        project: None,
        started_at: None,
        model: None,
        cost: None,
        context_tokens: None,
        active_subagents: 0,
        current_tool_call: None,
    };
    Description {
        session,
        events: Vec::new(),
        changes_at: None,
    }
}

/// `now` is by the clock that the events are dated by, and so is everything in what is returned.
pub fn describe(detail: SessionDetail, presence: Presence, marks: &Marks, now: Timestamp) -> Description {
    let since = presence.since.unwrap_or(Timestamp::MIN);
    let main = detail.threads.iter().find(|thread| thread.thread == ThreadId::Main);
    let current_tool_call = main
        .filter(|_| !matches!(presence.state, Some(LiveState::Idle | LiveState::Background)))
        .and_then(|main| open_calls(main, since).min_by_key(|call| call.started_at))
        .cloned();
    let model = main.and_then(|main| main.model.clone());

    let works = works_of(&detail, since, marks, now);
    let of_subagents = || {
        works
            .iter()
            .zip(&detail.threads)
            .filter(|(_, thread)| is_subagent(thread))
    };
    let active_subagents = of_subagents().filter(|(work, _)| **work != Work::Over).count();
    let changes_at = of_subagents().filter_map(|(work, _)| match work {
        Work::Active { until, .. } => Some(*until),
        Work::Over => None,
    });
    let changes_at = changes_at.min();

    let session = LiveSession {
        session: detail.summary.session,
        sources: presence.sources,
        state: presence.state,
        title: detail.summary.title,
        project: detail.summary.project,
        started_at: detail.summary.started_at,
        model,
        cost: Some(detail.summary.usage.cost),
        context_tokens: detail.context_tokens,
        active_subagents: active_subagents as u64,
        current_tool_call,
    };
    let events = detail.threads.into_iter().zip(works);
    let events = events.flat_map(|(thread, work)| events_of(thread, work)).collect();
    Description {
        session,
        events: LivePicture::feed_of(events),
        changes_at,
    }
}

fn is_subagent(thread: &ThreadDetail) -> bool {
    thread.thread != ThreadId::Main
}

/// Calls that a thread is still waiting for. A message can only follow once all earlier calls have ended, whether or not
/// that was recorded.
fn open_calls(thread: &ThreadDetail, since: Timestamp) -> impl Iterator<Item = &ToolCallDetail> {
    let latest_message = thread.context_over_time.last().map(|size| size.occurred_at);
    let since = since.max(latest_message.unwrap_or(Timestamp::MIN));
    let calls = thread.tool_calls.iter();
    calls.filter(move |call| call.outcome.is_none() && call.started_at >= since)
}

/// Whether the session needn't show any progress, because the main thread or a subagent is waiting for a tool.
pub fn waits_for_tool(detail: &SessionDetail, since: Option<Timestamp>, marks: &Marks, now: Timestamp) -> bool {
    let since = since.unwrap_or(Timestamp::MIN);
    let works = works_of(detail, since, marks, now).into_iter();
    let mut threads = detail.threads.iter().zip(works);
    threads.any(|(thread, work)| match thread.thread {
        ThreadId::Main => open_calls(thread, since).next().is_some(),
        ThreadId::Subagent(_) => matches!(
            work,
            Work::Active {
                waits_for_tool: true,
                ..
            }
        ),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    Over,
    Active {
        /// It counts as over then if nothing more happens.
        until: Timestamp,
        waits_for_tool: bool,
    },
}

/// Of each thread, in their order. That of the main thread means nothing.
fn works_of(detail: &SessionDetail, since: Timestamp, marks: &Marks, now: Timestamp) -> Vec<Work> {
    let mut ended_at = HashMap::new();
    for call in detail.threads.iter().flat_map(|thread| &thread.tool_calls) {
        if !marks.launches.contains_key(&call.id) {
            ended_at.insert(call.id.as_str(), call.ended_at);
        }
    }
    let works = detail.threads.iter().map(|thread| {
        let spawned_by = thread.spawning_tool_call.as_deref();
        let answered_at = spawned_by.and_then(|call| ended_at.get(call).copied().flatten());
        let ended_at = marks.finished.get(&thread.thread).copied().max(answered_at);
        work_of(thread, since, ended_at, now)
    });
    works.collect()
}

fn work_of(thread: &ThreadDetail, since: Timestamp, ended_at: Option<Timestamp>, now: Timestamp) -> Work {
    let Some(latest) = thread.ended_at.filter(|latest| *latest >= since) else {
        return Work::Over;
    };
    if ended_at.is_some_and(|ended_at| ended_at >= latest) {
        return Work::Over;
    }
    let waits_for_tool = open_calls(thread, since).next().is_some();
    let limit = if waits_for_tool {
        LONGEST_CALL_MS
    } else {
        LONGEST_GAP_MS
    };
    let until = latest.saturating_add(limit);
    if until > now {
        Work::Active { until, waits_for_tool }
    } else {
        Work::Over
    }
}

fn events_of(thread: ThreadDetail, work: Work) -> Vec<LiveEvent> {
    let mut events = Vec::new();
    if is_subagent(&thread) {
        let subagent_type = &thread.subagent_type;
        events.extend(thread.started_at.map(|started_at| LiveEventKind::SubagentStarted {
            subagent_type: subagent_type.clone(),
            started_at,
        }));
        let ended_at = thread.ended_at.filter(|_| work == Work::Over);
        events.extend(ended_at.map(|ended_at| LiveEventKind::SubagentEnded {
            subagent_type: subagent_type.clone(),
            ended_at,
        }));
    } else {
        events.extend(thread.turns.into_iter().map(LiveEventKind::Turn));
    }
    events.extend(thread.tool_calls.into_iter().map(LiveEventKind::ToolCall));
    events.extend(thread.compactions.into_iter().map(LiveEventKind::Compaction));
    let thread = thread.thread;
    let events = events.into_iter().map(|event| LiveEvent {
        thread: thread.clone(),
        event,
    });
    events.collect()
}
