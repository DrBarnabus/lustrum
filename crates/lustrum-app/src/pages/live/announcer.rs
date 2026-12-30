//! What a screen reader hears of the running sessions by itself: that one begins to wait.

use std::collections::BTreeSet;

use lustrum_format::exact_count;
use lustrum_model::SessionKey;

use crate::running::{Running, State, title};

#[derive(Debug, Default)]
pub struct Announcer {
    /// Those that did something else when their state was last known. One that waits when it is first seen, or after it was
    /// missing for a moment, has not only begun to.
    not_waiting: BTreeSet<SessionKey>,
    announced: Vec<SessionKey>,
    text: String,
}

impl Announcer {
    /// Looks at all sessions, so that a change of the filter isn't taken for one of a session. The text is only another one
    /// if somebody who passes the filter has begun to wait, and empty once one of those that it names doesn't any more, so
    /// that the same words can be heard again.
    pub fn look(&mut self, sessions: &[Running], passes: impl Fn(&Running) -> bool) -> &str {
        let waiting = || sessions.iter().filter(|session| session.state == State::Waiting);
        let mut new: Vec<_> = waiting()
            .filter(|session| self.not_waiting.remove(&session.session))
            .collect();
        new.retain(|session| passes(session));
        let others = sessions
            .iter()
            .filter(|session| !matches!(session.state, State::Waiting | State::NotKnown));
        self.not_waiting.extend(others.map(|session| session.session.clone()));

        let still_waits = |announced: &SessionKey| waiting().any(|session| session.session == *announced);
        if !new.is_empty() {
            let in_all = waiting().filter(|session| passes(session)).count();
            self.text = words(&new, in_all);
            self.announced = new.iter().map(|session| session.session.clone()).collect();
        } else if !self.announced.iter().all(still_waits) {
            self.text.clear();
            self.announced.clear();
        }
        &self.text
    }

    pub fn forget(&mut self) {
        *self = Self::default();
    }
}

fn words(new: &[&Running], in_all: usize) -> String {
    let titles: Vec<_> = new.iter().map(|session| title(session.title.as_deref())).collect();
    let text = match titles.as_slice() {
        [only] => format!("{only} waits for you"),
        [first @ .., last] => format!("{} and {last} wait for you", first.join(", ")),
        [] => String::new(),
    };
    if in_all > new.len() {
        format!("{text}, {} in all", exact_count(in_all as u64))
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::{LivePicture, LiveSessionUpdate, LiveState, LiveUpdate};

    use super::*;
    use crate::running::{Board, testing::session};

    fn hear(announcer: &mut Announcer, waiting: &[&str], busy: &[&str]) -> String {
        let of = |ids: &[&str], state| {
            let sessions = ids.iter().map(|id| LiveSessionUpdate {
                summary: session(id, Some(state), 0),
                events: Vec::new(),
                replaces_events: true,
            });
            sessions.collect::<Vec<_>>()
        };
        let mut picture = LivePicture::default();
        picture.apply(LiveUpdate {
            sessions: [of(waiting, LiveState::Waiting), of(busy, LiveState::Busy)].concat(),
            ended: Vec::new(),
        });
        let (sessions, _) = Board::default().look(&picture, 0, false);
        announcer
            .look(&sessions, |session| session.session.id != "hidden")
            .to_owned()
    }

    #[test]
    fn only_a_session_that_begins_to_wait_is_heard() {
        let announcer = &mut Announcer::default();
        assert_eq!(hear(announcer, &["a"], &["b"]), "", "it waited before");
        assert_eq!(hear(announcer, &["a", "b"], &[]), "Session b waits for you, 2 in all");
        assert_eq!(
            hear(announcer, &["a", "b"], &["c"]),
            "Session b waits for you, 2 in all"
        );
        // Somebody else has gone on.
        assert_eq!(hear(announcer, &["b"], &["a"]), "Session b waits for you, 2 in all");
        assert_eq!(hear(announcer, &[], &["a", "b"]), "");
        assert_eq!(hear(announcer, &["b"], &["a"]), "Session b waits for you");
        assert_eq!(
            hear(announcer, &["d"], &["a", "b"]),
            "",
            "nobody has seen it do anything else"
        );
    }

    #[test]
    fn one_that_was_missing_for_a_moment_and_still_waits_is_not_heard_again() {
        let announcer = &mut Announcer::default();
        hear(announcer, &["a"], &["b", "c"]);
        assert_eq!(hear(announcer, &["b"], &["c"]), "Session b waits for you");
        assert_eq!(hear(announcer, &[], &[]), "");
        assert_eq!(hear(announcer, &["a", "b"], &[]), "");
        assert_eq!(
            hear(announcer, &["a", "b", "c"], &[]),
            "Session c waits for you, 3 in all"
        );
    }

    #[test]
    fn several_at_once_are_heard_together() {
        let announcer = &mut Announcer::default();
        hear(announcer, &[], &["a", "b", "c"]);
        assert_eq!(
            hear(announcer, &["a", "b"], &["c"]),
            "Session a and Session b wait for you"
        );
        assert_eq!(hear(announcer, &["a"], &["b", "c"]), "", "the rest isn't said again");
        announcer.forget();
        assert_eq!(hear(announcer, &["a", "b", "c"], &[]), "");
    }

    #[test]
    fn one_that_the_filter_hides_is_not_heard_not_even_when_the_filter_goes() {
        let announcer = &mut Announcer::default();
        hear(announcer, &[], &["a", "hidden"]);
        assert_eq!(hear(announcer, &["hidden"], &["a"]), "");
        assert_eq!(announcer.look(&[], |_| true), "");
        assert_eq!(hear(announcer, &["a", "hidden"], &[]), "Session a waits for you");
    }
}
