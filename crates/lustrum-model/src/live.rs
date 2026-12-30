use std::{cmp::Ordering, collections::BTreeMap};

use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::{
    CompactionDetail, Cost, FirstOf, Project, SessionKey, ThreadId, Timestamp, ToolCallDetail, TurnDetail, named::named,
};

/// What a client doesn't know yet about the sessions that are running. The first one that it gets has all of them.
/// [`LivePicture`] puts them together.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveUpdate {
    /// Those that are new to the client, or in which anything has changed.
    pub sessions: Vec<LiveSessionUpdate>,
    /// Those that the client was told of, and that aren't running any more.
    pub ended: Vec<SessionKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSessionUpdate {
    /// Always complete, and takes the place of the one before.
    pub summary: LiveSession,
    /// Those that are new or have changed, in the order they began. Each takes the place of the earlier one about the
    /// same thing, which is one of the same kind and thread, and with the same ID if it has any.
    ///
    /// A session's feed is its last 200 events, by when something last happened in them, in the order they began. Those
    /// that only make room for others aren't told of.
    pub events: Vec<LiveEvent>,
    /// Whether nothing counts any more that the client was told of the session's events before.
    pub replaces_events: bool,
}

/// A session that is running. Everything from `title` to `context_tokens` is the same as in
/// [`SessionDetail`](crate::SessionDetail), and `None` until something is stored about the session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSession {
    pub session: SessionKey,
    /// The names of the sources that it is running in.
    pub sources: Vec<String>,
    /// `None` if the agent doesn't say, or says something that isn't known.
    pub state: Option<LiveState>,
    pub title: Option<String>,
    pub project: Option<Project>,
    /// The session's first event, which can be long before it was resumed.
    pub started_at: Option<Timestamp>,
    /// That of the main thread.
    pub model: Option<String>,
    pub cost: Option<Cost>,
    /// That of the main thread.
    pub context_tokens: Option<u64>,
    /// How many subagents are at work, however deeply nested. One that says nothing doesn't count after 5 minutes, or after
    /// an hour if it is waiting for a tool.
    ///
    /// They count in every state. While the session is idle, `at_work` lists none of them.
    pub active_subagents: u64,
    /// The main thread first, and then the subagents that count, in the order they began. At most
    /// [`Self::MOST_AT_WORK`] are listed. Empty while the session is idle, and until something is stored about it.
    ///
    /// The main thread isn't at work while the session is in the background, nor after its final reply for as long as a
    /// subagent is, until something new begins in it. If the state isn't known, it only is while it has an open call.
    pub at_work: FirstOf<ThreadAtWork>,
}

impl LiveSession {
    pub const MOST_AT_WORK: usize = 20;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadAtWork {
    pub thread: ThreadId,
    /// `None` for the main thread, and for a subagent if it isn't known.
    pub subagent_type: Option<String>,
    /// The call that it is waiting for, or `None` between calls. If there are several, the one that began first.
    ///
    /// While the session waits for a person, any open call can be the one that needs a permission. The time since it began
    /// is then not the time that it has been running.
    pub open_call: Option<ToolCallDetail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum LiveState {
    Idle,
    /// Its turn is over, but a command that it started still runs. Whoever groups or counts
    /// sessions takes it for busy.
    Background,
    Busy,
    /// It can't go on without a person, for example because it needs a permission.
    Waiting,
}

named!(LiveState);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveEvent {
    pub thread: ThreadId,
    /// `None` for the main thread, and for a subagent if it isn't known.
    pub subagent_type: Option<String>,
    pub event: LiveEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveEventKind {
    /// Only of the main thread.
    Turn(TurnDetail),
    ToolCall(ToolCallDetail),
    Compaction(CompactionDetail),
    SubagentStarted {
        started_at: Timestamp,
    },
    /// It can go to work again, which takes this event back.
    SubagentEnded {
        /// `None` if it isn't known.
        started_at: Option<Timestamp>,
        ended_at: Timestamp,
    },
}

impl LiveEvent {
    /// Whether both are about the same thing, so that the later one takes the place of the other.
    pub fn is_same(&self, other: &Self) -> bool {
        self.key() == other.key()
    }

    fn key(&self) -> (u8, &ThreadId, &str) {
        let (kind, id) = match &self.event {
            LiveEventKind::Turn(turn) => (0, turn.id.as_str()),
            LiveEventKind::SubagentStarted { .. } => (1, ""),
            LiveEventKind::ToolCall(call) => (2, call.id.as_str()),
            LiveEventKind::Compaction(compaction) => (3, compaction.id.as_str()),
            LiveEventKind::SubagentEnded { .. } => (4, ""),
        };
        (kind, &self.thread, id)
    }

    /// By when something last happened in them. Those of the same time have an order as well, so that everyone keeps the
    /// same ones.
    pub fn cmp_by_latest(&self, other: &Self) -> Ordering {
        (self.latest_at(), self.key()).cmp(&(other.latest_at(), other.key()))
    }

    pub fn began_at(&self) -> Option<Timestamp> {
        match &self.event {
            LiveEventKind::Turn(turn) => turn.started_at,
            LiveEventKind::ToolCall(call) => Some(call.started_at),
            LiveEventKind::Compaction(compaction) => Some(compaction.occurred_at),
            LiveEventKind::SubagentStarted { started_at } => Some(*started_at),
            LiveEventKind::SubagentEnded { ended_at, .. } => Some(*ended_at),
        }
    }

    /// The last that is known to have happened in it.
    pub fn latest_at(&self) -> Option<Timestamp> {
        let ended_at = match &self.event {
            LiveEventKind::Turn(turn) => turn.ended_at,
            LiveEventKind::ToolCall(call) => call.ended_at,
            LiveEventKind::Compaction(_)
            | LiveEventKind::SubagentStarted { .. }
            | LiveEventKind::SubagentEnded { .. } => None,
        };
        ended_at.max(self.began_at())
    }
}

/// The running sessions as a client knows them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LivePicture {
    pub sessions: BTreeMap<SessionKey, PicturedSession>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PicturedSession {
    pub summary: LiveSession,
    pub events: Vec<LiveEvent>,
}

impl LivePicture {
    pub const MOST_EVENTS: usize = 200;

    /// Updates must be applied in the order they came, from the first one of the subscription on.
    pub fn apply(&mut self, update: LiveUpdate) {
        for ended in &update.ended {
            self.sessions.remove(ended);
        }
        for LiveSessionUpdate {
            summary,
            events: new,
            replaces_events,
        } in update.sessions
        {
            let known = self.sessions.remove(&summary.session);
            let mut events = known
                .filter(|_| !replaces_events)
                .map_or_else(Vec::new, |known| known.events);
            events.retain(|old| !new.iter().any(|event| event.is_same(old)));
            events.extend(new);
            let events = Self::feed_of(events);
            self.sessions
                .insert(summary.session.clone(), PicturedSession { summary, events });
        }
    }

    /// What a feed has of a session's events.
    pub fn feed_of(mut events: Vec<LiveEvent>) -> Vec<LiveEvent> {
        events.sort_by(LiveEvent::cmp_by_latest);
        events.drain(..events.len().saturating_sub(Self::MOST_EVENTS));
        events.sort_by(|one, other| (one.began_at(), one.key()).cmp(&(other.began_at(), other.key())));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(id: &str) -> SessionKey {
        SessionKey {
            agent_type: "agent-a".to_owned(),
            id: id.to_owned(),
        }
    }

    fn update(id: &str, events: Vec<LiveEvent>, replaces_events: bool) -> LiveUpdate {
        let summary = LiveSession {
            session: key(id),
            sources: Vec::new(),
            state: None,
            title: None,
            project: None,
            started_at: None,
            model: None,
            cost: None,
            context_tokens: None,
            active_subagents: 0,
            at_work: FirstOf::default(),
        };
        let session = LiveSessionUpdate {
            summary,
            events,
            replaces_events,
        };
        LiveUpdate {
            sessions: vec![session],
            ended: Vec::new(),
        }
    }

    fn call(id: &str, started_at: Timestamp, ended_at: Option<Timestamp>) -> LiveEvent {
        LiveEvent {
            thread: ThreadId::Main,
            subagent_type: None,
            event: LiveEventKind::ToolCall(ToolCallDetail {
                id: id.to_owned(),
                tool: "tool-shell".to_owned(),
                descriptor: None,
                started_at,
                has_exact_start: true,
                ended_at,
                outcome: None,
                input_bytes: None,
                result_bytes: None,
            }),
        }
    }

    fn of_subagent(id: &str, event: LiveEventKind) -> LiveEvent {
        LiveEvent {
            thread: ThreadId::Subagent(id.to_owned()),
            subagent_type: Some("picker".to_owned()),
            event,
        }
    }

    fn started(id: &str, started_at: Timestamp) -> LiveEvent {
        of_subagent(id, LiveEventKind::SubagentStarted { started_at })
    }

    fn ended(id: &str, ended_at: Timestamp) -> LiveEvent {
        let started_at = None;
        of_subagent(id, LiveEventKind::SubagentEnded { started_at, ended_at })
    }

    fn events(picture: &LivePicture) -> &[LiveEvent] {
        &picture.sessions[&key("session-1")].events
    }

    #[test]
    fn an_event_takes_the_place_of_the_one_about_the_same_thing_and_of_no_other() {
        let mut picture = LivePicture::default();
        let first = vec![call("toolu_1", 1, None), started("pear", 2), ended("pear", 5)];
        picture.apply(update("session-1", first, true));
        let elsewhere = LiveEvent {
            thread: ThreadId::Subagent("pear".to_owned()),
            ..call("toolu_1", 3, None)
        };

        let new = vec![
            call("toolu_1", 1, Some(9)),
            elsewhere.clone(),
            started("plum", 4),
            ended("pear", 8),
        ];
        picture.apply(update("session-1", new, false));

        let expected = [
            call("toolu_1", 1, Some(9)),
            started("pear", 2),
            elsewhere,
            started("plum", 4),
            ended("pear", 8),
        ];
        assert_eq!(events(&picture), expected);
        picture.apply(update("session-1", vec![started("pear", 2)], true));
        assert_eq!(events(&picture), [started("pear", 2)]);
    }

    #[test]
    fn a_session_is_there_until_it_has_ended() {
        let mut picture = LivePicture::default();
        picture.apply(update("session-1", Vec::new(), true));
        picture.apply(update("session-2", Vec::new(), true));
        assert_eq!(picture.sessions.len(), 2);

        let ended = vec![key("session-1")];
        picture.apply(LiveUpdate {
            ended,
            ..LiveUpdate::default()
        });

        assert_eq!(picture.sessions.into_keys().collect::<Vec<_>>(), [key("session-2")]);
    }

    #[test]
    fn a_feed_keeps_the_events_in_which_something_happened_last() {
        let mut picture = LivePicture::default();
        let many = (0..200).map(|number| call(&number.to_string(), number, None));
        picture.apply(update("session-1", many.collect(), true));

        let new = vec![call("0", 0, Some(500)), call("new", 300, None)];
        picture.apply(update("session-1", new, false));

        let begun: Vec<_> = events(&picture).iter().filter_map(LiveEvent::began_at).collect();
        let expected: Vec<_> = [0].into_iter().chain(2..200).chain([300]).collect();
        assert_eq!(begun, expected);
    }
}
