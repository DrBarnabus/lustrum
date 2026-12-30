//! Which session is chosen, and what becomes of the choice when that session ends or the filter hides it.

use lustrum_model::{LiveSession, SessionKey, Timestamp};

use crate::{
    data::Chosen,
    running::{Running, passes},
};

/// What is known of the running sessions at one moment.
pub struct Moment<'a> {
    /// Those that pass the filter, in their order.
    pub shown: &'a [Running],
    pub find: &'a dyn Fn(&SessionKey) -> Option<&'a LiveSession>,
    pub filter: &'a Chosen,
    /// Whether this is how things are, and not how they were before nobody followed them.
    pub is_now: bool,
    /// When a session that isn't there any more can have ended. `None` if nobody followed them for a while.
    pub ended_at: Option<Timestamp>,
}

/// An update never changes it. It is the first session when the page opens, and later the one that was chosen.
#[derive(Debug, Default)]
pub struct Choice {
    session: Option<SessionKey>,
    last: Option<Last>,
    ended: Option<Ended>,
    /// By the filter, which then leaves no other session either.
    is_hidden: bool,
    is_page_opening: bool,
}

/// How the chosen session was last seen.
#[derive(Debug)]
struct Last {
    card: Running,
    session: LiveSession,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    /// `None` if nobody followed the session at that time.
    pub at: Option<Timestamp>,
}

impl Choice {
    pub fn choose(&mut self, session: SessionKey) {
        if self.session.as_ref() != Some(&session) {
            *self = Self {
                session: Some(session),
                ..Self::default()
            };
        }
    }

    /// A session that has ended is only kept for as long as the page is open.
    pub fn leave_page(&mut self) {
        if self.ended.is_some() {
            *self = Self::default();
        }
        self.is_page_opening = true;
    }

    pub fn session(&self) -> Option<&SessionKey> {
        self.session.as_ref()
    }

    /// The card of the chosen session if it has ended, unless the filter hides it.
    pub fn ended(&self) -> Option<(&Running, Ended)> {
        let last = self.last.as_ref().filter(|_| !self.is_hidden)?;
        Some((&last.card, self.ended?))
    }

    pub fn renew(&mut self, moment: &Moment) {
        if let Some(chosen) = &self.session {
            let running = (moment.find)(chosen);
            let card = moment.shown.iter().find(|card| card.session == *chosen);
            match (card, running) {
                (Some(card), Some(session)) => {
                    self.last = Some(Last {
                        card: card.clone(),
                        session: session.clone(),
                    });
                    (self.ended, self.is_hidden) = (None, false);
                }
                (None, Some(_)) => (self.ended, self.is_hidden) = (None, true),
                (_, None) => {
                    self.ended = self.ended.or(Some(Ended { at: moment.ended_at }));
                    let last = self.last.as_ref();
                    self.is_hidden = !last.is_some_and(|last| passes(moment.filter, &last.session));
                }
            }
            let is_over = self.ended.is_some() && self.is_page_opening;
            if is_over || (self.is_hidden && !moment.shown.is_empty()) {
                *self = Self {
                    is_page_opening: self.is_page_opening,
                    ..Self::default()
                };
            }
        }
        if moment.is_now {
            self.is_page_opening = false;
            if let (None, Some(first)) = (&self.session, moment.shown.first()) {
                self.session = Some(first.session.clone());
                self.renew(moment);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use lustrum_model::{LivePicture, LiveSessionUpdate, LiveUpdate};

    use super::*;
    use crate::running::{Board, testing::session};

    struct Page {
        choice: Choice,
        filter: Chosen,
        sources: BTreeMap<&'static str, &'static str>,
    }

    impl Page {
        fn new() -> Self {
            Self {
                choice: Choice::default(),
                filter: Chosen::default(),
                sources: BTreeMap::new(),
            }
        }

        /// The chosen session, and when it has ended if it has.
        fn look(&mut self, ids: &[&'static str], is_now: bool, ended_at: Option<Timestamp>) -> Option<String> {
            let mut picture = LivePicture::default();
            let sessions = ids.iter().zip(0..).map(|(id, at)| LiveSessionUpdate {
                summary: LiveSession {
                    sources: self
                        .sources
                        .get(id)
                        .map(|source| (*source).to_owned())
                        .into_iter()
                        .collect(),
                    ..session(id, None, at)
                },
                events: Vec::new(),
                replaces_events: true,
            });
            picture.apply(LiveUpdate {
                sessions: sessions.collect(),
                ended: Vec::new(),
            });
            let (mut shown, _) = Board::default().look(&picture, 0, true);
            let find = |key: &SessionKey| picture.sessions.get(key).map(|pictured| &pictured.summary);
            shown.retain(|card| passes(&self.filter, find(&card.session).unwrap()));
            self.choice.renew(&Moment {
                shown: &shown,
                find: &find,
                filter: &self.filter,
                is_now,
                ended_at,
            });
            let id = self.choice.session()?.id.clone();
            Some(match self.choice.ended() {
                Some((_, Ended { at: Some(at) })) => format!("{id} ended {at}"),
                Some((_, Ended { at: None })) => format!("{id} ended"),
                None => id,
            })
        }

        fn now(&mut self, ids: &[&'static str]) -> Option<String> {
            self.look(ids, true, Some(9))
        }

        fn choose(&mut self, id: &str) {
            self.choice.choose(session(id, None, 0).session);
        }
    }

    fn some(id: &str) -> Option<String> {
        Some(id.to_owned())
    }

    #[test]
    fn the_first_is_chosen_and_an_update_never_changes_that() {
        let mut page = Page::new();
        assert_eq!(page.now(&[]), None);
        assert_eq!(page.now(&["a", "b"]), some("a"));
        assert_eq!(page.now(&["b", "a"]), some("a"));
        page.choose("b");
        assert_eq!(page.now(&["a", "b", "c"]), some("b"));
    }

    #[test]
    fn a_picture_from_before_chooses_nothing() {
        let mut page = Page::new();
        assert_eq!(page.look(&["a"], false, None), None);
        assert_eq!(page.now(&["b"]), some("b"));
    }

    #[test]
    fn one_that_has_ended_stays_until_another_is_chosen_or_it_is_back() {
        let mut page = Page::new();
        page.now(&["a", "b"]);
        assert_eq!(page.now(&["b"]), some("a ended 9"));
        assert_eq!(page.look(&["b", "c"], true, Some(20)), some("a ended 9"));
        assert_eq!(page.now(&["a", "b"]), some("a"));

        assert_eq!(page.look(&[], true, None), some("a ended"));
        page.choose("b");
        assert_eq!(page.now(&["b"]), some("b"));
        assert!(page.choice.ended().is_none());
    }

    #[test]
    fn leaving_the_page_keeps_the_choice_only_if_the_session_goes_on() {
        let mut page = Page::new();
        page.now(&["a", "b"]);
        page.choose("b");
        page.now(&["a", "b"]);
        page.choice.leave_page();
        assert_eq!(page.look(&["a", "b"], false, None), some("b"));
        assert_eq!(page.now(&["a", "b"]), some("b"));

        page.now(&["a"]);
        page.choice.leave_page();
        assert_eq!(page.now(&["a"]), some("a"));

        // One that ended in the meantime was never seen to end.
        page.choice.leave_page();
        assert_eq!(page.now(&["c"]), some("c"));
    }

    #[test]
    fn a_filter_that_hides_the_chosen_one_chooses_the_first_that_it_leaves() {
        let mut page = Page::new();
        page.sources = [("a", "wsl"), ("b", "windows")].into();
        let only = |source: &str| Chosen {
            sources: vec![source.to_owned()],
            ..Chosen::default()
        };
        page.now(&["a", "b"]);
        page.filter = only("windows");
        assert_eq!(page.now(&["a", "b"]), some("b"));

        // While nothing is left, the choice is kept for when the filter goes.
        page.filter = only("elsewhere");
        page.now(&["a", "b"]);
        page.filter = Chosen::default();
        assert_eq!(page.now(&["a", "b"]), some("b"));

        page.now(&["a"]);
        page.filter = only("wsl");
        assert_eq!(page.now(&["a"]), some("a"));
        page.now(&[]);
        page.filter = only("windows");
        page.now(&[]);
        assert!(page.choice.ended().is_none());
    }
}
