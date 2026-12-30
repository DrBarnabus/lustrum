//! What is shown of a running session, from everything that is stored about it.

#[cfg(test)]
mod tests;

use std::collections::HashMap;

use lustrum_model::{
    FirstOf, LiveEvent, LiveEventKind, LivePicture, LiveSession, LiveState, SessionDetail, SessionKey, ThreadAtWork,
    ThreadDetail, ThreadId, Timestamp, ToolCallDetail, activity::LONGEST_GAP_MS,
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
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Marks {
    /// When threads last finished their work. One has gone on if anything happened in it later.
    pub finished: HashMap<ThreadId, Timestamp>,
    /// When the main thread last got a prompt.
    pub prompted_at: Option<Timestamp>,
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
        at_work: FirstOf::default(),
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
    let at_work = at_work(&detail.threads, &works, presence.state, since, marks);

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
        at_work,
    };
    let events = detail.threads.into_iter().zip(works);
    let events = events.flat_map(|(thread, work)| events_of(thread, work)).collect();
    Description {
        session,
        events: LivePicture::feed_of(events),
        changes_at,
    }
}

/// `threads` are in the order that they are listed in.
fn at_work(
    threads: &[ThreadDetail],
    works: &[Work],
    state: Option<LiveState>,
    since: Timestamp,
    marks: &Marks,
) -> FirstOf<ThreadAtWork> {
    let is_active = |(thread, work): (&ThreadDetail, &Work)| is_subagent(thread) && *work != Work::Over;
    let has_active_subagent = threads.iter().zip(works).any(is_active);
    let mut listed = FirstOf::default();
    for (thread, work) in threads.iter().zip(works) {
        let open_call = open_calls(thread, since).min_by_key(|call| call.started_at);
        let is_at_work = match (state, &thread.thread) {
            (Some(LiveState::Idle), _) | (Some(LiveState::Background), ThreadId::Main) => false,
            // With nobody else at work, only what the main thread does next can be missing.
            (Some(LiveState::Busy | LiveState::Waiting), ThreadId::Main) => {
                open_call.is_some() || !has_active_subagent || !main_has_finished(thread, marks)
            }
            (None, ThreadId::Main) => open_call.is_some(),
            (_, ThreadId::Subagent(_)) => *work != Work::Over,
        };
        if !is_at_work {
            continue;
        }
        listed.total += 1;
        if listed.first.len() < LiveSession::MOST_AT_WORK {
            listed.first.push(ThreadAtWork {
                thread: thread.thread.clone(),
                subagent_type: thread.subagent_type.clone(),
                open_call: open_call.cloned(),
            });
        }
    }
    listed
}

/// Whether nothing has begun in it since it finished its work. When it ended doesn't tell, because the recorded duration
/// of a turn can end later.
fn main_has_finished(main: &ThreadDetail, marks: &Marks) -> bool {
    let Some(finished_at) = marks.finished.get(&ThreadId::Main) else {
        return false;
    };
    if marks.prompted_at.is_some_and(|prompted_at| prompted_at >= *finished_at) {
        return false;
    }
    let messages = main.context_over_time.iter().map(|size| size.occurred_at);
    let calls = main.tool_calls.iter().map(|call| call.started_at);
    messages.chain(calls).all(|began_at| began_at <= *finished_at)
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
        let started_at = thread.started_at;
        events.extend(started_at.map(|started_at| LiveEventKind::SubagentStarted { started_at }));
        let ended_at = thread.ended_at.filter(|_| work == Work::Over);
        events.extend(ended_at.map(|ended_at| LiveEventKind::SubagentEnded { started_at, ended_at }));
    } else {
        events.extend(thread.turns.into_iter().map(LiveEventKind::Turn));
    }
    events.extend(thread.tool_calls.into_iter().map(LiveEventKind::ToolCall));
    events.extend(thread.compactions.into_iter().map(LiveEventKind::Compaction));
    let ThreadDetail {
        thread, subagent_type, ..
    } = thread;
    let events = events.into_iter().map(|event| LiveEvent {
        thread: thread.clone(),
        subagent_type: subagent_type.clone(),
        event,
    });
    events.collect()
}
