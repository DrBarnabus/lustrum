use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use lustrum_model::{LiveEvent, LivePicture, LiveSession, LiveSessionUpdate, LiveUpdate, SessionKey};

use super::connection::Connection;

/// Raised with each change.
type Revision = u64;

/// The picture of the running sessions, and the clients that are kept up to date with it. A client that is slow gets
/// everything that has changed meanwhile at once, so nothing is kept for it.
#[derive(Default)]
pub struct LiveFeed(Mutex<Picture>);

/// How much of the picture a client has.
#[derive(Debug, Default)]
pub struct Known {
    /// `None` if it has never been told of anything.
    revision: Option<Revision>,
    sessions: BTreeSet<SessionKey>,
}

impl Known {
    pub fn has_begun(&self) -> bool {
        self.revision.is_some()
    }
}

#[derive(Default)]
struct Picture {
    revision: Revision,
    sessions: BTreeMap<SessionKey, Entry>,
    subscribers: Vec<Weak<Connection>>,
    /// Says that there is a new subscriber to whoever keeps the picture up to date.
    tell_of_subscriber: Option<Box<dyn Fn() + Send>>,
}

struct Entry {
    session: LiveSession,
    changed_in: Revision,
    /// With when each last changed.
    events: Vec<(LiveEvent, Revision)>,
    /// When something last went that a client could still have.
    replaced_in: Revision,
}

impl LiveFeed {
    /// `events` are the last ones, in the order they began. Never waits for a client.
    pub fn set(&self, session: LiveSession, events: Vec<LiveEvent>) {
        let mut picture = self.lock();
        let revision = picture.revision + 1;
        let has_changed = match picture.sessions.get_mut(&session.session) {
            Some(entry) => entry.replace(session, events, revision),
            None => {
                let entry = Entry {
                    events: events.into_iter().map(|event| (event, revision)).collect(),
                    changed_in: revision,
                    replaced_in: revision,
                    session,
                };
                picture.sessions.insert(entry.session.session.clone(), entry);
                true
            }
        };
        if has_changed {
            picture.advance();
        }
    }

    /// Never waits for a client.
    pub fn remove(&self, session: &SessionKey) {
        let mut picture = self.lock();
        if picture.sessions.remove(session).is_some() {
            picture.advance();
        }
    }

    /// From now on, whoever keeps the picture up to date is told of each new subscriber, which then has to wait until
    /// [`Self::let_subscribers_begin`].
    pub fn attach(&self, tell_of_subscriber: impl Fn() + Send + 'static) {
        self.lock().tell_of_subscriber = Some(Box::new(tell_of_subscriber));
    }

    /// The opposite of [`Self::attach`]. Nobody is left waiting.
    pub fn detach(&self) {
        self.lock().tell_of_subscriber = None;
        self.let_subscribers_begin();
    }

    pub fn let_subscribers_begin(&self) {
        self.lock().tell(|connection| connection.let_live_begin());
    }

    pub fn is_wanted(&self) -> bool {
        let mut picture = self.lock();
        picture.tell(|connection| connection.is_subscribed_to_live());
        !picture.subscribers.is_empty()
    }

    /// Everything that changes later than this reaches the connection.
    pub fn subscribe(&self, connection: &Arc<Connection>, id: u64, slot: Option<String>) {
        let mut picture = self.lock();
        connection.begin_live_subscription(id, slot, picture.tell_of_subscriber.is_none());
        let subscriber = Arc::downgrade(connection);
        if !picture.subscribers.iter().any(|other| other.ptr_eq(&subscriber)) {
            picture.subscribers.push(subscriber);
        }
        if let Some(tell_of_subscriber) = &picture.tell_of_subscriber {
            tell_of_subscriber();
        }
    }

    /// Everything that isn't known yet, which then is.
    pub fn update(&self, known: &mut Known) -> LiveUpdate {
        let picture = self.lock();
        let (now, before) = (picture.revision, known.revision.unwrap_or(0));
        let mut update = LiveUpdate::default();
        for (key, entry) in &picture.sessions {
            let is_new = known.sessions.insert(key.clone());
            if is_new || entry.changed_in > before {
                let replaces_events = is_new || entry.replaced_in > before;
                let events = entry.events.iter();
                let events = events.filter(|(_, changed_in)| replaces_events || *changed_in > before);
                update.sessions.push(LiveSessionUpdate {
                    summary: entry.session.clone(),
                    events: events.map(|(event, _)| event.clone()).collect(),
                    replaces_events,
                });
            }
        }
        let ended = known.sessions.iter().filter(|key| !picture.sessions.contains_key(*key));
        update.ended = ended.cloned().collect();
        known.sessions.retain(|key| picture.sessions.contains_key(key));
        known.revision = Some(now);
        update
    }

    fn lock(&self) -> MutexGuard<'_, Picture> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Picture {
    fn advance(&mut self) {
        self.revision += 1;
        self.tell(|connection| connection.note_live_change());
    }

    /// Forgets those for which it returns `false`, because they aren't subscribed any more.
    fn tell(&mut self, tell: impl Fn(&Connection) -> bool) {
        self.subscribers
            .retain(|subscriber| subscriber.upgrade().is_some_and(|connection| tell(&connection)));
    }
}

impl Entry {
    /// Returns whether anything is different.
    fn replace(&mut self, session: LiveSession, events: Vec<LiveEvent>, revision: Revision) -> bool {
        let earliest = events.iter().min_by(|one, other| one.cmp_by_latest(other));
        // A client may keep those that only made room for others.
        let is_earlier = |old: &LiveEvent| earliest.is_some_and(|earliest| old.cmp_by_latest(earliest).is_lt());
        let made_room = |old: &LiveEvent| events.len() >= LivePicture::MOST_EVENTS && is_earlier(old);
        let is_missing = |old: &LiveEvent| !made_room(old) && !events.iter().any(|event| event.is_same(old));
        let has_lost_any = self.events.iter().any(|(old, _)| is_missing(old));
        let events: Vec<_> = events
            .into_iter()
            .map(|event| {
                let unchanged = self.events.iter().find(|(old, _)| *old == event);
                let changed_in = unchanged.map_or(revision, |(_, changed_in)| *changed_in);
                (event, changed_in)
            })
            .collect();
        let has_changed = self.session != session || has_lost_any || self.events != events;
        if has_lost_any {
            self.replaced_in = revision;
        }
        if has_changed {
            self.changed_in = revision;
        }
        self.session = session;
        self.events = events;
        has_changed
    }
}

impl fmt::Debug for LiveFeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("LiveFeed").finish_non_exhaustive()
    }
}
