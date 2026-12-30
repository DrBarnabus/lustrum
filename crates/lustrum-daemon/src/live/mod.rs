//! Which sessions are running, and what they are doing. Kept only in memory.

mod describe;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io, mem,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use lustrum_collect::{RunningFollower, RunningSession, SignOfLife, claude_code::Item};
use lustrum_model::{LiveState, SessionDetail, SessionKey, Source, ThreadId, Timestamp};
use lustrum_store::{OpenError, ReadError, ReadOnlyStore};

use crate::server::LiveFeed;
use describe::{LONGEST_CALL_MS, Marks, Presence, describe, describe_unread, waits_for_tool};

/// How long a session that should be making progress is running after the last sign of it, if nobody can tell whether its
/// process is.
const LONGEST_SILENCE_MS: Timestamp = 5 * 60_000;
/// The same for one that waits for a person, a tool or a command in the background.
const LONGEST_PATIENCE_MS: Timestamp = 24 * 60 * 60_000;

/// From reading a session until reading it again.
const SHORTEST_REST: Duration = Duration::from_millis(250);
/// How many times as long as reading a session takes nothing else is read. All sessions share it.
const REST_FOR_TIME_READING: u32 = 4;

/// From reading a session in vain until trying again.
const TIME_TO_RETRY: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });

/// The longest wait for a time of day. A machine that was asleep would otherwise wait on when it wakes up.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

/// How long new subscribers, and the sessions of sources that are leaving, wait for a source to say which sessions are
/// running.
const LONGEST_WAIT_FOR_SOURCE: Duration = Duration::from_secs(if cfg!(test) { 30 } else { 2 });

type SourceId = u64;

type Mark<T> = (SessionKey, T, Timestamp);

#[derive(Debug, Default)]
struct News {
    /// Whether it had only just happened, as far as anyone can tell.
    is_new: bool,
    /// With the latest event that was among it.
    sessions: BTreeMap<SessionKey, Option<Timestamp>>,
    finished: Vec<Mark<ThreadId>>,
    prompted: Vec<(SessionKey, Timestamp)>,
    launches: Vec<Mark<String>>,
}

#[derive(Debug)]
enum Event {
    /// Always comes before anything else of that source.
    Followed(SourceId),
    Open(SourceId, OpenSessions),
    Left(SourceId),
    Stored(News),
    Repriced,
    Subscribed,
    Stop,
}

/// Knows which sessions are running in the background, and keeps the picture of them up to date for as long as anyone
/// wants it, until it is dropped.
#[derive(Debug)]
pub struct LiveTracker {
    events: Sender<Event>,
    feed: Arc<LiveFeed>,
    last_source: AtomicU64,
    thread: Option<JoinHandle<()>>,
}

/// A source whose sessions are part of the picture. Once this is dropped, they leave it as soon as no source is awaited.
#[derive(Debug)]
pub struct LiveSource {
    id: SourceId,
    events: Sender<Event>,
    follower: Option<RunningFollower>,
}

impl Drop for LiveSource {
    fn drop(&mut self) {
        // First, so that nothing is heard of it afterwards.
        self.follower = None;
        let _ = self.events.send(Event::Left(self.id));
    }
}

impl LiveTracker {
    /// Subscribers wait until [`Self::welcome_subscribers`]. Drop it before the writer closes the database, which can't
    /// remove its log while anyone else has it open.
    pub fn start(database: PathBuf, feed: Arc<LiveFeed>) -> io::Result<Self> {
        let (events, received) = mpsc::channel();
        let tracking = Tracking::new(database, Arc::clone(&feed));
        let thread = thread::Builder::new()
            .name("live".to_owned())
            .spawn(move || tracking.run(&received))?;
        Ok(Self {
            events,
            feed,
            last_source: AtomicU64::new(0),
            thread: Some(thread),
        })
    }

    /// To be called once the sources from the start are followed. Each subscriber then begins as soon as every source has
    /// said which sessions are running, or has taken too long to.
    pub fn welcome_subscribers(&self) {
        let events = self.events.clone();
        self.feed.attach(move || {
            let _ = events.send(Event::Subscribed);
        });
    }

    pub fn follow(&self, source: &Source) -> io::Result<LiveSource> {
        let id = self.last_source.fetch_add(1, Relaxed) + 1;
        let _ = self.events.send(Event::Followed(id));
        let events = self.events.clone();
        let (name, agent_type) = (source.name.clone(), source.agent_type.clone());
        let follower = RunningFollower::start(source, move |sessions| {
            let open = OpenSessions {
                name: name.clone(),
                agent_type: agent_type.clone(),
                sessions,
            };
            let _ = events.send(Event::Open(id, open));
        })?;
        Ok(LiveSource {
            id,
            events: self.events.clone(),
            follower: Some(follower),
        })
    }

    /// Says what has just been stored, and whether it can be from long ago, as in an import or a reindex. It never waits.
    pub fn note_stored(&self, agent_type: &str, items: &[Item], can_be_old: bool) {
        let _ = self.events.send(Event::Stored(News::of(agent_type, items, can_be_old)));
    }

    /// Says that prices were stored that can change what any session costs. It never waits.
    pub fn note_new_prices(&self) {
        let _ = self.events.send(Event::Repriced);
    }
}

impl Drop for LiveTracker {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl News {
    fn of(agent_type: &str, items: &[Item], can_be_old: bool) -> Self {
        let key = |id: &str| SessionKey {
            agent_type: agent_type.to_owned(),
            id: id.to_owned(),
        };
        let mut news = Self {
            is_new: !can_be_old,
            ..Self::default()
        };
        for item in items {
            let batch = &item.batch;
            let of_sessions = batch
                .sessions
                .iter()
                .map(|session| (&session.id, session.last_event_at));
            let of_requests = batch
                .client_requests
                .iter()
                .map(|request| (&request.thread.session, None));
            let of_threads = batch.threads.iter().map(|thread| (&thread.key.session, None));
            for (id, latest) in of_sessions.chain(of_requests).chain(of_threads) {
                let known = news.sessions.entry(key(id)).or_default();
                *known = latest.max(*known);
            }
            let finished = item.finished.iter();
            news.finished
                .extend(finished.map(|end| (key(&end.thread.session), end.thread.thread.clone(), end.at)));
            // Everything in an item is about one session.
            if let Some(session) = batch.sessions.first() {
                news.prompted.extend(item.prompted_at.map(|at| (key(&session.id), at)));
                let launches = item.launches.iter();
                news.launches
                    .extend(launches.map(|launch| (key(&session.id), launch.tool_call.clone(), launch.at)));
            }
        }
        news
    }
}

#[derive(Debug, thiserror::Error)]
enum ReadingError {
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error(transparent)]
    Read(#[from] ReadError),
}

#[derive(Debug)]
struct OpenSessions {
    name: String,
    agent_type: String,
    sessions: Vec<RunningSession>,
}

/// The same moment on the clock that measures time, and on the one that events are dated by.
#[derive(Debug, Clone, Copy)]
struct Now {
    at: Instant,
    date: Timestamp,
}

impl Now {
    fn read() -> Self {
        Self {
            at: Instant::now(),
            date: jiff::Timestamp::now().as_millisecond(),
        }
    }
}

/// A session that is running, or would be with a new sign of life.
#[derive(Debug)]
struct Tracked {
    /// Since when there is something to read.
    outdated_since: Option<Instant>,
    /// `None` until it has been read.
    rested_at: Option<Instant>,
    /// When it has to be looked at again even if nothing happens.
    changes_at: Option<Timestamp>,
    /// By the clock of the machine that it runs on.
    latest_event: Option<Timestamp>,
    /// When the latest event was noticed, by the clock of this one.
    grew_at: Option<Timestamp>,
    /// How far that clock is behind this one. Every event is noticed at least that much later than its own time, so it is
    /// the least that was seen.
    lag: Option<Timestamp>,
    has_failed: bool,
}

impl Tracked {
    fn new(now: Now) -> Self {
        Self {
            outdated_since: Some(now.at),
            rested_at: None,
            changes_at: None,
            latest_event: None,
            grew_at: None,
            lag: None,
            has_failed: false,
        }
    }

    /// Unless it `is_new`, an event can only be dated by its own time.
    fn note_event(&mut self, event: Option<Timestamp>, is_new: bool, now: Now) {
        let Some(event) = event.filter(|event| Some(*event) > self.latest_event) else {
            return;
        };
        let is_growth = is_new && self.latest_event.is_some();
        let noticed_at = if is_growth { now.date } else { event.min(now.date) };
        self.grew_at = self.grew_at.max(Some(noticed_at));
        if is_growth || event > now.date {
            let lag = now.date.saturating_sub(event);
            self.lag = Some(self.lag.map_or(lag, |known| known.min(lag)));
        }
        self.latest_event = Some(event);
    }

    fn due_since(&self, now: Now) -> Option<Instant> {
        let overdue_ms = self.changes_at.and_then(|at| u64::try_from(now.date - at).ok());
        let changed_at = overdue_ms.map(|ms| now.at.checked_sub(Duration::from_millis(ms)).unwrap_or(now.at));
        self.outdated_since.into_iter().chain(changed_at).min()
    }

    fn has_rested(&self, now: Now) -> bool {
        self.rested_at.is_none_or(|rested_at| rested_at <= now.at)
    }
}

/// A process that has a session open, or may have.
struct Holder<'a> {
    source: &'a str,
    session: &'a RunningSession,
    /// The last sign of it, or `None` if it is known to be running.
    seen_at: Option<Timestamp>,
}

struct Tracking {
    database: PathBuf,
    /// Only open while there are sessions to read.
    store: Option<ReadOnlyStore>,
    feed: Arc<LiveFeed>,
    sources: BTreeMap<SourceId, OpenSessions>,
    /// Those that haven't said yet which sessions are running, and until when each is waited for.
    awaited: BTreeMap<SourceId, Instant>,
    /// Those that are no longer followed. One can be followed anew, so their sessions stay until no source is awaited.
    leaving: BTreeSet<SourceId>,
    has_newcomers: bool,
    sessions: BTreeMap<SessionKey, Tracked>,
    marks: HashMap<SessionKey, Marks>,
    /// Nothing is read again before.
    rested_at: Option<Instant>,
}

impl Tracking {
    fn new(database: PathBuf, feed: Arc<LiveFeed>) -> Self {
        Self {
            database,
            store: None,
            feed,
            sources: BTreeMap::new(),
            awaited: BTreeMap::new(),
            leaving: BTreeSet::new(),
            has_newcomers: false,
            sessions: BTreeMap::new(),
            marks: HashMap::new(),
            rested_at: None,
        }
    }

    fn run(mut self, events: &Receiver<Event>) {
        loop {
            let first = match self.wait(Now::read()) {
                None => events.recv().map_err(RecvTimeoutError::from),
                Some(wait) => events.recv_timeout(wait),
            };
            let first = match first {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            for event in first.into_iter().chain(events.try_iter()) {
                match event {
                    Event::Followed(source) => self.wait_for(source, Now::read()),
                    Event::Open(source, open) => self.replace(source, Some(open), Now::read()),
                    Event::Left(source) => self.let_go(source),
                    Event::Stored(news) => self.note_stored(news, Now::read()),
                    Event::Repriced => self.note_new_prices(Now::read()),
                    Event::Subscribed => self.has_newcomers = true,
                    Event::Stop => return,
                }
            }
            self.settle(Now::read());
            self.read_next(Now::read());
        }
    }

    /// `None` if only an event can change anything.
    fn wait(&self, now: Now) -> Option<Duration> {
        let is_held_up = self.has_newcomers || !self.leaving.is_empty();
        let given_up_at = self.awaited.values().max().filter(|_| is_held_up);
        let until_given_up = given_up_at.map(|at| at.saturating_duration_since(now.at));
        until_given_up.into_iter().chain(self.time_until_reading(now)).min()
    }

    fn time_until_reading(&self, now: Now) -> Option<Duration> {
        if self.sessions.is_empty() || !self.feed.is_wanted() {
            return None;
        }
        let rest = |rested_at: Option<Instant>| {
            rested_at.map_or(Duration::ZERO, |rested_at| rested_at.saturating_duration_since(now.at))
        };
        let waits = self.sessions.values().filter_map(|tracked| {
            let rest = rest(tracked.rested_at).max(rest(self.rested_at));
            if tracked.due_since(now).is_some() {
                return Some(rest);
            }
            let left = tracked.changes_at?.saturating_sub(now.date);
            Some(Duration::from_millis(left.unsigned_abs()).min(LONGEST_WAIT).max(rest))
        });
        waits.min()
    }

    fn wait_for(&mut self, source: SourceId, now: Now) {
        self.awaited.insert(source, now.at + LONGEST_WAIT_FOR_SOURCE);
    }

    fn let_go(&mut self, source: SourceId) {
        self.awaited.remove(&source);
        self.leaving.insert(source);
    }

    /// Ends what only ran in sources that have left and lets new subscribers begin, unless a source still has to say which
    /// sessions are running.
    fn settle(&mut self, now: Now) {
        self.awaited.retain(|_, until| *until > now.at);
        if !self.awaited.is_empty() {
            return;
        }
        for source in mem::take(&mut self.leaving) {
            self.replace(source, None, now);
        }
        if mem::take(&mut self.has_newcomers) {
            self.catch_up(now);
        }
    }

    fn replace(&mut self, source: SourceId, open: Option<OpenSessions>, now: Now) {
        self.awaited.remove(&source);
        let old = match open {
            Some(open) => self.sources.insert(source, open),
            None => self.sources.remove(&source),
        };
        let (old, new) = (old.as_ref(), self.sources.get(&source));
        for key in different(old, new).chain(different(new, old)).collect::<BTreeSet<_>>() {
            let is_open = self.sources.values().any(|open| open.about(&key).next().is_some());
            if is_open {
                let tracked = self.sessions.entry(key).or_insert_with(|| Tracked::new(now));
                tracked.outdated_since.get_or_insert(now.at);
            } else {
                self.sessions.remove(&key);
                self.feed.remove(&key);
            }
        }
    }

    fn note_stored(&mut self, news: News, now: Now) {
        // Whatever a subagent did longer ago is over in any case.
        let earliest = now.date.saturating_sub(LONGEST_CALL_MS);
        let sessions = &self.sessions;
        let is_needed = |session: &SessionKey, thread: &ThreadId, at: Timestamp| {
            at >= earliest || (*thread == ThreadId::Main && sessions.contains_key(session))
        };
        for (session, marks) in &mut self.marks {
            marks.finished.retain(|thread, at| is_needed(session, thread, *at));
            marks.prompted_at = marks.prompted_at.filter(|at| is_needed(session, &ThreadId::Main, *at));
            marks.launches.retain(|_, at| *at >= earliest);
        }
        self.marks.retain(|_, marks| *marks != Marks::default());
        let finished = news.finished.into_iter();
        for (session, thread, at) in finished.filter(|(session, thread, at)| is_needed(session, thread, *at)) {
            // Another transcript of the session can be read later and be older.
            let known = self.marks.entry(session).or_default().finished.entry(thread);
            known.and_modify(|known| *known = at.max(*known)).or_insert(at);
        }
        let prompted = news.prompted.into_iter();
        for (session, at) in prompted.filter(|(session, at)| is_needed(session, &ThreadId::Main, *at)) {
            let marks = self.marks.entry(session).or_default();
            marks.prompted_at = marks.prompted_at.max(Some(at));
        }
        for (session, call, at) in news.launches.into_iter().filter(|(.., at)| *at >= earliest) {
            self.marks.entry(session).or_default().launches.insert(call, at);
        }
        for (session, latest_event) in news.sessions {
            if let Some(tracked) = self.sessions.get_mut(&session) {
                tracked.note_event(latest_event, news.is_new, now);
                tracked.outdated_since.get_or_insert(now.at);
            }
        }
    }

    fn note_new_prices(&mut self, now: Now) {
        for tracked in self.sessions.values_mut() {
            tracked.outdated_since.get_or_insert(now.at);
        }
    }

    /// Reads whatever has changed while nobody wanted to know, and then lets those begin who have subscribed.
    fn catch_up(&mut self, now: Now) {
        // While others are subscribed, only what was never read is missing.
        let has_rested = self.has_rested(now);
        let is_missing = |tracked: &Tracked| {
            let can_be_read = tracked.rested_at.is_none() || (has_rested && tracked.has_rested(now));
            can_be_read && tracked.due_since(now).is_some()
        };
        let missing = self.sessions.iter().filter(|(_, tracked)| is_missing(tracked));
        let missing: Vec<_> = missing.map(|(key, _)| key.clone()).collect();
        for key in missing {
            self.read(&key, now);
        }
        self.feed.let_subscribers_begin();
    }

    fn read_next(&mut self, now: Now) {
        if self.sessions.is_empty() || !self.feed.is_wanted() {
            self.store = None;
            return;
        }
        if !self.has_rested(now) {
            return;
        }
        let rested = self.sessions.iter().filter(|(_, tracked)| tracked.has_rested(now));
        let due = rested.filter_map(|(key, tracked)| Some((tracked.due_since(now)?, key)));
        if let Some((_, key)) = due.min() {
            let key = key.clone();
            self.read(&key, now);
        }
    }

    fn has_rested(&self, now: Now) -> bool {
        self.rested_at.is_none_or(|rested_at| rested_at <= now.at)
    }

    fn rest_after(&mut self, reading: Duration, now: Now) {
        let begins_at = self.rested_at.map_or(now.at, |rested_at| rested_at.max(now.at));
        self.rested_at = Some(begins_at + reading + reading * REST_FOR_TIME_READING);
    }

    fn read(&mut self, key: &SessionKey, now: Now) {
        let started = Instant::now();
        let result = self.look_at(key, now);
        let elapsed = started.elapsed();
        self.rest_after(elapsed, now);
        if result.is_err() {
            self.store = None;
        }
        let Some(tracked) = self.sessions.get_mut(key) else {
            return;
        };
        if let Err(error) = &result
            && !tracked.has_failed
        {
            tracing::warn!("a running session could not be read, which is tried again: {error}");
        }
        tracked.has_failed = result.is_err();
        tracked.outdated_since = result.is_err().then_some(now.at);
        let rest = if result.is_err() { TIME_TO_RETRY } else { SHORTEST_REST };
        tracked.rested_at = Some(now.at + elapsed + rest);
        tracked.changes_at = result.unwrap_or_default();
    }

    /// Returns when it has to be looked at again even if nothing happens.
    fn look_at(&mut self, key: &SessionKey, now: Now) -> Result<Option<Timestamp>, ReadingError> {
        let store = match &mut self.store {
            Some(store) => store,
            store => store.insert(ReadOnlyStore::open(&self.database)?),
        };
        let snapshot = store.snapshot()?;
        let id = snapshot.find_session(&key.id, Some(&key.agent_type))?;
        let detail = id.map(|id| snapshot.session(id)).transpose()?;
        drop(snapshot);

        let mut lag = 0;
        if let Some(tracked) = self.sessions.get_mut(key) {
            tracked.note_event(detail.as_ref().and_then(|detail| detail.ended_at), false, now);
            lag = tracked.lag.unwrap_or(0);
        }
        let no_marks = Marks::default();
        let marks = self.marks.get(key).unwrap_or(&no_marks);
        let Some((presence, silent_at)) = self.presence_of(key, detail.as_ref(), marks, now) else {
            self.feed.remove(key);
            return Ok(None);
        };
        let shown = match detail {
            Some(detail) => describe(detail, presence, marks, now.date.saturating_sub(lag)),
            None => describe_unread(key.clone(), presence),
        };
        self.feed.set(shown.session, shown.events);
        let changes_at = shown.changes_at.map(|at| at.saturating_add(lag));
        Ok(changes_at.into_iter().chain(silent_at).min())
    }

    /// `None` if it isn't running. Otherwise also says when the first of its processes will have been silent for too long.
    fn presence_of(
        &self,
        key: &SessionKey,
        detail: Option<&SessionDetail>,
        marks: &Marks,
        now: Now,
    ) -> Option<(Presence, Option<Timestamp>)> {
        let mut presence = Presence::default();
        let mut silent_at: Option<Timestamp> = None;
        let mut sources = BTreeSet::new();
        let tracked = self.sessions.get(key);
        let grew_at = tracked.and_then(|tracked| tracked.grew_at);
        let date_there = now
            .date
            .saturating_sub(tracked.and_then(|tracked| tracked.lag).unwrap_or(0));
        for holder in self.sources.values().flat_map(|open| open.holders_of(key, grew_at)) {
            let session = holder.session;
            if let Some(seen_at) = holder.seen_at {
                let is_patient = matches!(
                    session.state,
                    Some(LiveState::Idle | LiveState::Background | LiveState::Waiting)
                ) || detail
                    .is_some_and(|detail| waits_for_tool(detail, session.since, marks, date_there));
                let limit = if is_patient {
                    LONGEST_PATIENCE_MS
                } else {
                    LONGEST_SILENCE_MS
                };
                let end = seen_at.saturating_add(limit);
                if end <= now.date {
                    continue;
                }
                silent_at = silent_at.into_iter().chain([end]).min();
            }
            sources.insert(holder.source.to_owned());
            presence.state = presence.state.max(session.state);
            presence.since = presence.since.into_iter().chain(session.since).min();
        }
        presence.sources = sources.into_iter().collect();
        (!presence.sources.is_empty()).then_some((presence, silent_at))
    }
}

impl OpenSessions {
    fn about(&self, key: &SessionKey) -> impl Iterator<Item = &RunningSession> {
        let is_agent = self.agent_type == key.agent_type;
        let sessions = self.sessions.iter().filter(move |_| is_agent);
        sessions.filter(|session| session.id == key.id)
    }

    /// Every process that is running, and of those that can't be checked only the last to write. An earlier one was left
    /// behind, and what happens in the session is no sign of it. `grew_at` is when that was last noticed.
    fn holders_of(&self, key: &SessionKey, grew_at: Option<Timestamp>) -> Vec<Holder<'_>> {
        let mut holders = Vec::new();
        let mut last: Option<(Timestamp, Timestamp, &RunningSession)> = None;
        for session in self.about(key) {
            match session.sign_of_life {
                SignOfLife::Process => holders.push(Holder {
                    source: &self.name,
                    session,
                    seen_at: None,
                }),
                SignOfLife::File { written_at, noticed_at } => {
                    if last.is_none_or(|(latest, ..)| written_at > latest) {
                        last = Some((written_at, noticed_at, session));
                    }
                }
            }
        }
        if let Some((_, noticed_at, session)) = last {
            let grew_at = grew_at.filter(|_| holders.is_empty());
            holders.push(Holder {
                source: &self.name,
                session,
                seen_at: Some(noticed_at).max(grew_at),
            });
        }
        holders
    }
}

/// The sessions of one that the other doesn't have in just the same way.
fn different<'a>(
    of: Option<&'a OpenSessions>,
    other: Option<&'a OpenSessions>,
) -> impl Iterator<Item = SessionKey> + 'a {
    let is_known = move |session| other.is_some_and(|other| other.sessions.contains(session));
    of.into_iter().flat_map(move |open| {
        let changed = open.sessions.iter().filter(move |session| !is_known(*session));
        changed.map(|session| SessionKey {
            agent_type: open.agent_type.clone(),
            id: session.id.clone(),
        })
    })
}
