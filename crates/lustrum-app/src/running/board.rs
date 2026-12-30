//! Which sessions are running, in an order that people can follow with their eyes.

use std::{collections::BTreeMap, time::Duration};

use lustrum_model::{
    Cost, LivePicture, LiveSession, LiveState, Project, SessionKey, ThreadId, Timestamp, ToolCallDetail,
};

use crate::timeline::short_name;

/// How long a new state has to hold before the session moves to its place, in milliseconds.
const HOLDS_FOR: Timestamp = 5000;
/// How long a call has to run before it is named, in milliseconds. Most are over by then.
const NAMED_AFTER: Timestamp = 3000;
const SECOND: Timestamp = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Waiting,
    Busy,
    Background,
    Idle,
    NotKnown,
}

impl State {
    pub const ALL: [Self; 5] = [Self::Waiting, Self::Busy, Self::Background, Self::Idle, Self::NotKnown];

    fn of(state: Option<LiveState>) -> Self {
        match state {
            Some(LiveState::Waiting) => Self::Waiting,
            Some(LiveState::Busy) => Self::Busy,
            Some(LiveState::Background) => Self::Background,
            Some(LiveState::Idle) => Self::Idle,
            None => Self::NotKnown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub session: SessionKey,
    pub state: State,
    /// The state that decides its place, which follows the other one up to five seconds later.
    pub group: State,
    pub title: Option<String>,
    pub project: Option<Project>,
    pub call: Option<Call>,
    pub subagents: u64,
    pub model: Option<String>,
    pub context_tokens: Option<u64>,
    pub cost: Option<Cost>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub name: String,
    /// `None` while the session waits, because the call needn't be what it waits for.
    pub seconds: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Board {
    places: BTreeMap<SessionKey, Place>,
}

#[derive(Debug)]
struct Place {
    state: State,
    /// Another state that the session has had since then.
    leaving_for: Option<(State, Timestamp)>,
}

impl Board {
    /// The sessions in their order, and how long that stays true if there is no news. Calls take extra looks, so they are
    /// only there if they are wanted.
    pub fn look(&mut self, picture: &LivePicture, now: Timestamp, has_calls: bool) -> (Vec<Running>, Option<Duration>) {
        self.places.retain(|session, _| picture.sessions.contains_key(session));
        let mut next: Option<Timestamp> = None;
        let mut look_after = |time: Timestamp| next = Some(next.map_or(time, |next| next.min(time)));
        let mut sessions = Vec::new();
        for pictured in picture.sessions.values() {
            let session = &pictured.summary;
            let state = State::of(session.state);
            let place = self.places.entry(session.session.clone()).or_insert(Place {
                state,
                leaving_for: None,
            });
            if let Some(left) = place.follow(state, now) {
                look_after(left);
            }
            let call = main_call(session).filter(|_| has_calls);
            let call = call.and_then(|call| {
                let until_named = call.started_at.saturating_add(NAMED_AFTER).saturating_sub(now);
                let is_named = until_named <= 0;
                if !is_named {
                    look_after(until_named);
                } else if state != State::Waiting {
                    // All durations change at once, when a second of the clock is over.
                    look_after(until_next_second(now));
                }
                is_named.then(|| Call {
                    name: short_name(call).into_owned(),
                    seconds: (state != State::Waiting).then(|| seconds_since(call.started_at, now)),
                })
            });
            // Whatever began at an unknown time comes last.
            let order = (place.state, session.started_at.is_none(), session.started_at);
            sessions.push((order, shown(session, state, place.state, call)));
        }
        sessions.sort_by(|(one, first), (other, second)| (one, &first.session).cmp(&(other, &second.session)));
        let sessions = sessions.into_iter().map(|(_, session)| session).collect();
        let next = next.map(|time| Duration::from_millis(time.unsigned_abs().max(1)));
        (sessions, next)
    }
}

impl Place {
    /// Returns the time until the session moves, if it stays in its new state.
    fn follow(&mut self, state: State, now: Timestamp) -> Option<Timestamp> {
        if state == self.state || state == State::Waiting {
            self.state = state;
            self.leaving_for = None;
            return None;
        }
        let since = match self.leaving_for {
            // The clock can be set back.
            Some((other, since)) if other == state => since.min(now),
            _ => now,
        };
        let left = since + HOLDS_FOR - now;
        if left <= 0 {
            self.state = state;
            self.leaving_for = None;
            return None;
        }
        self.leaving_for = Some((state, since));
        Some(left)
    }
}

fn main_call(session: &LiveSession) -> Option<&ToolCallDetail> {
    let first = session.at_work.first.first();
    let main = first.filter(|thread| thread.thread == ThreadId::Main)?;
    main.open_call.as_ref()
}

/// All durations change at once, when a second of the clock is over. A clock that runs behind counts none.
pub fn seconds_since(started_at: Timestamp, now: Timestamp) -> u64 {
    let seconds = now.div_euclid(SECOND) - started_at.div_euclid(SECOND);
    u64::try_from(seconds).unwrap_or(0)
}

/// In milliseconds.
pub fn until_next_second(now: Timestamp) -> Timestamp {
    SECOND - now.rem_euclid(SECOND)
}

fn shown(session: &LiveSession, state: State, group: State, call: Option<Call>) -> Running {
    Running {
        session: session.session.clone(),
        state,
        group,
        title: session.title.clone(),
        project: session.project.clone(),
        call,
        subagents: session.active_subagents,
        model: session.model.clone(),
        context_tokens: session.context_tokens,
        cost: session.cost,
    }
}

#[cfg(test)]
pub mod testing {
    use lustrum_model::{
        FirstOf, LiveSession, LiveState, SessionKey, ThreadAtWork, ThreadId, Timestamp, ToolCallDetail,
    };

    pub fn session(id: &str, state: Option<LiveState>, started_at: Timestamp) -> LiveSession {
        LiveSession {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: id.to_owned(),
            },
            sources: Vec::new(),
            state,
            title: Some(format!("Session {id}")),
            project: None,
            started_at: Some(started_at),
            model: None,
            cost: None,
            context_tokens: None,
            active_subagents: 0,
            at_work: FirstOf::default(),
        }
    }

    /// The main thread is the only one at work, and waits for a call.
    pub fn in_call(descriptor: Option<&str>, started_at: Timestamp) -> FirstOf<ThreadAtWork> {
        let open_call = ToolCallDetail {
            id: "toolu_1".to_owned(),
            tool: "Bash".to_owned(),
            descriptor: descriptor.map(str::to_owned),
            started_at,
            has_exact_start: true,
            ended_at: None,
            outcome: None,
            input_bytes: None,
            result_bytes: None,
        };
        let main = ThreadAtWork {
            thread: ThreadId::Main,
            subagent_type: None,
            open_call: Some(open_call),
        };
        FirstOf::new([main].into_iter())
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{LiveSessionUpdate, LiveUpdate};

    use super::{
        testing::{in_call, session},
        *,
    };

    const START: Timestamp = 1_798_545_600_000;

    fn picture(sessions: impl IntoIterator<Item = LiveSession>) -> LivePicture {
        let mut picture = LivePicture::default();
        let sessions = sessions.into_iter().map(|summary| LiveSessionUpdate {
            summary,
            events: Vec::new(),
            replaces_events: true,
        });
        picture.apply(LiveUpdate {
            sessions: sessions.collect(),
            ended: Vec::new(),
        });
        picture
    }

    fn ids(sessions: &[Running]) -> Vec<&str> {
        sessions.iter().map(|session| session.session.id.as_str()).collect()
    }

    fn ms(milliseconds: u64) -> Option<Duration> {
        Some(Duration::from_millis(milliseconds))
    }

    #[test]
    fn sessions_stand_by_state_and_then_by_when_they_began() {
        use LiveState::{Background, Busy, Idle, Waiting};
        let of_unknown_start = LiveSession {
            started_at: None,
            ..session("late", Some(Busy), 0)
        };
        let picture = picture([
            session("a", None, 1),
            session("b", Some(Idle), 1),
            session("c", Some(Background), 1),
            session("d", Some(Busy), 3),
            session("e", Some(Busy), 2),
            of_unknown_start,
            session("f", Some(Waiting), 9),
        ]);
        let (sessions, next) = Board::default().look(&picture, START, true);
        assert_eq!(ids(&sessions), ["f", "e", "d", "late", "c", "b", "a"]);
        assert_eq!(next, None);
    }

    #[test]
    fn a_session_moves_once_its_new_state_has_held_for_five_seconds() {
        use LiveState::{Background, Busy, Idle};
        let with = |state| picture([session("a", Some(state), 1), session("b", Some(Busy), 2)]);
        let mut board = Board::default();
        board.look(&with(Busy), START, true);

        let (sessions, next) = board.look(&with(Idle), START, true);
        assert_eq!((ids(&sessions), next), (vec!["a", "b"], ms(5000)));
        assert_eq!(sessions[0].state, State::Idle, "the state itself is said at once");
        assert_eq!(sessions[0].group, State::Busy);
        let (sessions, next) = board.look(&with(Idle), START + 4000, true);
        assert_eq!((ids(&sessions), next), (vec!["a", "b"], ms(1000)));

        // Another state begins anew.
        let (sessions, next) = board.look(&with(Background), START + 4500, true);
        assert_eq!((ids(&sessions), next), (vec!["a", "b"], ms(5000)));
        let (sessions, next) = board.look(&with(Background), START + 9500, true);
        assert_eq!((ids(&sessions), next), (vec!["b", "a"], None));
        assert_eq!(sessions[1].group, State::Background);
    }

    #[test]
    fn a_short_change_of_state_moves_nobody() {
        use LiveState::{Busy, Idle};
        let with = |state| picture([session("a", Some(state), 1), session("b", Some(Busy), 2)]);
        let mut board = Board::default();
        board.look(&with(Busy), START, true);
        board.look(&with(Idle), START + 1000, true);
        assert_eq!(board.look(&with(Busy), START + 2000, true).1, None);
        let (sessions, _) = board.look(&with(Idle), START + 7000, true);
        assert_eq!(ids(&sessions), ["a", "b"]);
    }

    #[test]
    fn a_session_that_waits_moves_up_at_once_and_down_again_later() {
        use LiveState::{Busy, Waiting};
        let with = |state| picture([session("a", Some(Busy), 1), session("b", Some(state), 2)]);
        let mut board = Board::default();
        board.look(&with(Busy), START, true);
        assert_eq!(ids(&board.look(&with(Waiting), START, true).0), ["b", "a"]);
        assert_eq!(ids(&board.look(&with(Busy), START + 1, true).0), ["b", "a"]);
        assert_eq!(ids(&board.look(&with(Busy), START + 5001, true).0), ["a", "b"]);
    }

    #[test]
    fn a_clock_that_is_set_back_only_begins_the_time_anew() {
        use LiveState::{Busy, Idle};
        let with = |state| picture([session("a", Some(state), 1)]);
        let mut board = Board::default();
        board.look(&with(Busy), START, true);
        board.look(&with(Idle), START, true);
        assert_eq!(board.look(&with(Idle), START - 3_600_000, true).1, ms(5000));
    }

    #[test]
    fn a_call_is_named_after_three_seconds_and_counted_once_a_second() {
        let of = |state, descriptor| {
            picture([LiveSession {
                at_work: in_call(descriptor, START + 200),
                ..session("a", Some(state), 1)
            }])
        };
        let look = |picture: &LivePicture, now| {
            let (sessions, next) = Board::default().look(picture, now, true);
            (sessions[0].call.clone(), next)
        };
        let named = |name: &str, seconds| {
            Some(Call {
                name: name.to_owned(),
                seconds,
            })
        };
        let busy = of(LiveState::Busy, Some("cargo test"));
        assert_eq!(look(&busy, START + 3_000), (None, ms(200)));
        assert_eq!(look(&busy, START + 3_199), (None, ms(1)));
        assert_eq!(look(&busy, START + 3_200), (named("cargo test", Some(3)), ms(800)));
        assert_eq!(look(&busy, START + 72_400), (named("cargo test", Some(72)), ms(600)));
        assert_eq!(
            look(&of(LiveState::Busy, None), START + 4_000).0,
            named("Bash", Some(4))
        );
        // The clocks of two machines differ.
        assert_eq!(look(&busy, START - 9_000).0, None);

        let waiting = of(LiveState::Waiting, Some("git push"));
        assert_eq!(look(&waiting, START + 60_000), (named("git push", None), None));
        assert_eq!(Board::default().look(&busy, START + 60_000, false).1, None);
    }

    #[test]
    fn the_call_of_a_subagent_is_not_that_of_its_session() {
        let mut background = LiveSession {
            at_work: in_call(Some("cargo test"), START),
            ..session("a", Some(LiveState::Background), 1)
        };
        background.at_work.first[0].thread = ThreadId::Subagent("pear".to_owned());

        let (sessions, next) = Board::default().look(&picture([background]), START + 60_000, true);

        assert_eq!((&sessions[0].call, next), (&None, None));
    }
}
