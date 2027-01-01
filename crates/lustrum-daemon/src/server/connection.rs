use std::{
    collections::VecDeque,
    io, mem,
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

use lustrum_model::{LiveUpdate, SessionRequest};
use lustrum_protocol::{
    Answer, ClientMessage, Freshness, Hello, MAX_REQUEST_BYTES, Request, RequestError, ServiceMessage,
    connection::Stream,
    frame::{self, Frame, FrameError},
};
use lustrum_query::worker::{self, Failure, Refusal};
use serde::Deserialize;

use super::{ChangeFeed, Desk, LiveFeed, Services, live::Known};
use crate::{
    collecting::Canceller,
    lock, prices, reindex,
    supervisor::{self, JobId, Outcome},
};

/// With this many requests that haven't been answered in full, no more are read. That limits what one client can make
/// this process remember.
pub const MOST_UNFINISHED: usize = 16;
pub const TIME_BETWEEN_NOTICES: Duration = Duration::from_millis(500);
/// Shorter, because no client asks anything because of one.
pub const TIME_BETWEEN_LIVE_UPDATES: Duration = Duration::from_millis(250);

#[derive(Debug)]
pub struct Connection {
    number: u64,
    stream: Stream,
    state: Mutex<State>,
    has_message: Condvar,
    has_room: Condvar,
}

/// Never locked while something is read, written or asked.
#[derive(Debug, Default)]
struct State {
    is_greeted: bool,
    waiting: Vec<Waiting>,
    messages: VecDeque<ServiceMessage>,
    subscription: Option<Subscription>,
    live: Option<LiveSubscription>,
    /// The client has asked the service to stop, whether or not it can still be told of it.
    must_stop: bool,
    /// Nothing is added to the messages any more.
    has_ended: bool,
}

#[derive(Debug)]
struct Waiting {
    job: JobId,
    id: u64,
    slot: Option<String>,
    work: Work,
}

/// Who works on an answer.
#[derive(Debug)]
enum Work {
    Analytics,
    /// A thread of its own, which reads the database.
    Lookup {
        sync: Option<Canceller>,
    },
    /// The thread of a lookup that isn't needed any more, but hasn't ended yet.
    Superseded,
}

impl Work {
    fn cancel(&self, job: JobId, services: &Services) {
        match self {
            Self::Analytics => services.analytics.cancel(job),
            Self::Lookup { sync: Some(sync) } => sync.cancel(),
            Self::Lookup { sync: None } | Self::Superseded => {}
        }
    }
}

#[derive(Debug)]
struct Subscription {
    id: u64,
    slot: Option<String>,
    /// How fresh the data is, if the client hasn't been told of it.
    news: Option<Freshness>,
    next_notice: Instant,
}

/// To the picture of the running sessions.
#[derive(Debug)]
struct LiveSubscription {
    id: u64,
    slot: Option<String>,
    /// Whether the picture is up to date.
    can_begin: bool,
    /// Whether anything has changed since the client was last told of the picture, which is so before it ever was.
    has_news: bool,
    next_notice: Instant,
    /// What the client has been told.
    known: Known,
}

/// What the client is told next.
enum Next {
    Message(ServiceMessage),
    /// Whatever is new to the subscription with that ID once this is sent.
    Live {
        id: u64,
        known: Known,
    },
}

#[derive(Deserialize)]
struct OnlyId {
    id: u64,
}

impl Connection {
    pub fn new(number: u64, stream: Stream) -> Self {
        Self {
            number,
            stream,
            state: Mutex::default(),
            has_message: Condvar::new(),
            has_room: Condvar::new(),
        }
    }

    pub fn is_greeted(&self) -> bool {
        lock(&self.state).is_greeted
    }

    /// Ends the connection, whatever its threads are doing.
    pub fn close(&self) {
        self.end();
        self.stream.close();
    }

    pub fn serve(self: &Arc<Self>, services: &Arc<Services>) -> io::Result<()> {
        let Ok(client) = Hello::exchange(&self.stream) else {
            return Ok(());
        };
        lock(&self.state).is_greeted = true;
        let (writing, needed) = (Arc::clone(self), Arc::clone(services));
        let writer = thread::Builder::new()
            .name("answers".to_owned())
            .spawn(move || writing.write_messages(&needed))?;
        self.read_requests(&client, services);
        let waiting = mem::take(&mut lock(&self.state).waiting);
        for waiting in waiting {
            waiting.work.cancel(waiting.job, services);
        }
        self.end();
        let _ = writer.join();
        if lock(&self.state).must_stop {
            services.stopper.stop();
        }
        Ok(())
    }

    fn read_requests(self: &Arc<Self>, client: &Hello, services: &Services) {
        while self.wait_for_room() {
            let body = match frame::read_body(&mut &self.stream, MAX_REQUEST_BYTES) {
                Ok(Some(body)) => body,
                Err(FrameError::TooLarge) => return self.refuse(None, RequestError::RequestTooLarge),
                Ok(None) | Err(_) => return self.close(),
            };
            match frame::parse::<ClientMessage>(&body) {
                Ok(message) if client.is_compatible() || message.request == Request::Stop => {
                    self.begin(message, services);
                }
                _ => {
                    let id = frame::parse::<OnlyId>(&body).ok().map(|message| message.id);
                    self.refuse(id, RequestError::NotUnderstood);
                    if id.is_none() {
                        return;
                    }
                }
            }
        }
    }

    fn begin(self: &Arc<Self>, ClientMessage { id, slot, request }: ClientMessage, services: &Services) {
        if let Some((job, work)) = slot.as_deref().and_then(|slot| self.free(slot)) {
            work.cancel(job, services);
        }
        let request = match request {
            Request::Status => {
                let freshness = services.changes.freshness();
                let answer = Answer::Status(Box::new(services.status.describe()));
                return self.send(ServiceMessage::Answer { id, freshness, answer });
            }
            Request::Overview(request) => worker::Request::Overview(request),
            Request::Report(request) => worker::Request::Report(request),
            Request::Sessions(request) => worker::Request::Sessions(request),
            Request::Tool(request) => worker::Request::Tool(request),
            Request::Efficiency(request) => worker::Request::Efficiency(request),
            Request::Session(request) => return self.begin_session(id, slot, request, &services.desk),
            Request::Prices(_) if !services.status.has_stored_prices() => {
                return self.refuse(Some(id), RequestError::Preparing);
            }
            Request::Prices(request) => {
                return self.begin_lookup(id, slot, None, &services.desk, move |desk, is_wanted| {
                    let (prices, freshness) = desk.prices(request, is_wanted)?;
                    Ok((Answer::Prices(prices), freshness))
                });
            }
            Request::Projects => {
                return self.begin_lookup(id, slot, None, &services.desk, |desk, is_wanted| {
                    let (projects, freshness) = desk.projects(is_wanted)?;
                    Ok((Answer::Projects(projects), freshness))
                });
            }
            Request::FilterOptions => {
                return self.begin_lookup(id, slot, None, &services.desk, |desk, is_wanted| {
                    let (options, freshness) = desk.filter_options(is_wanted)?;
                    Ok((Answer::FilterOptions(options), freshness))
                });
            }
            Request::FindSessions(request) => {
                return self.begin_lookup(id, slot, None, &services.desk, move |desk, is_wanted| {
                    let (sessions, freshness) = desk.find_sessions(&request, is_wanted)?;
                    Ok((Answer::FoundSessions(sessions), freshness))
                });
            }
            Request::SubscribeToChanges => return services.changes.subscribe(self, id, slot),
            Request::SubscribeToLive => return services.live.subscribe(self, id, slot),
            Request::Reindex(request) => {
                let begun = reindex::begin(request, &services.status, &services.changes, &services.rereader);
                return self.confirm(id, begun, Answer::Reindexing, &services.changes);
            }
            Request::UpdatePrices => {
                let begun = prices::begin(&services.status, &services.changes, &services.price_checker);
                return self.confirm(id, begun, Answer::UpdatingPrices, &services.changes);
            }
            Request::Stop => {
                lock(&self.state).must_stop = true;
                return self.send(ServiceMessage::Stopping { id });
            }
        };
        let job = JobId::new();
        lock(&self.state).waiting.push(Waiting {
            job,
            id,
            slot,
            work: Work::Analytics,
        });
        let connection = Arc::downgrade(self);
        let changes = Arc::clone(&services.changes);
        // An import that began or ended meanwhile may have been under way when the data was read.
        let was_importing = changes.freshness().is_importing;
        services
            .analytics
            .ask(job, Some(self.number), &request, move |outcome| {
                if let Some(connection) = connection.upgrade() {
                    let is_importing = was_importing || changes.freshness().is_importing;
                    connection.finish(job, answer_of(outcome, is_importing));
                }
            });
    }

    fn begin_session(self: &Arc<Self>, id: u64, slot: Option<String>, request: SessionRequest, desk: &Desk) {
        let (syncing, sync) = desk.begin(&request).unzip();
        self.begin_lookup(id, slot, sync, desk, move |desk, is_wanted| {
            let (session, freshness) = desk.session(&request, syncing, is_wanted)?;
            Ok((Answer::Session(session), freshness))
        });
    }

    /// Answers on a thread of its own with what `look_up` reads.
    fn begin_lookup(
        self: &Arc<Self>,
        id: u64,
        slot: Option<String>,
        sync: Option<Canceller>,
        desk: &Desk,
        look_up: impl FnOnce(&Desk, &dyn Fn() -> bool) -> Result<(Answer, Freshness), RequestError> + Send + 'static,
    ) {
        let job = JobId::new();
        lock(&self.state).waiting.push(Waiting {
            job,
            id,
            slot,
            work: Work::Lookup { sync },
        });
        let (connection, desk) = (Arc::downgrade(self), desk.clone());
        let spawned = thread::Builder::new().name("lookup".to_owned()).spawn(move || {
            let is_wanted = || {
                connection
                    .upgrade()
                    .is_some_and(|connection| connection.is_waiting_for(job))
            };
            let outcome = look_up(&desk, &is_wanted);
            if let Some(connection) = connection.upgrade() {
                connection.finish(job, outcome);
            }
        });
        if let Err(error) = spawned {
            tracing::warn!("a thread to read the database with couldn't be started: {error}");
            self.finish(job, Err(RequestError::OutOfThreads));
        }
    }

    fn is_waiting_for(&self, job: JobId) -> bool {
        let state = lock(&self.state);
        let waiting = state.waiting.iter().find(|waiting| waiting.job == job);
        waiting.is_some_and(|waiting| !matches!(waiting.work, Work::Superseded))
    }

    /// Ends what was asked in the slot before, and returns what isn't needed for it any more.
    fn free(&self, slot: &str) -> Option<(JobId, Work)> {
        let mut state = lock(&self.state);
        if let Some(old) = state.subscription.take_if(|old| old.slot.as_deref() == Some(slot)) {
            self.add(&mut state, superseded(old.id));
        }
        if let Some(old) = state.live.take_if(|old| old.slot.as_deref() == Some(slot)) {
            self.add(&mut state, superseded(old.id));
        }
        let index = state.waiting.iter().position(|old| old.slot.as_deref() == Some(slot))?;
        let old = state.waiting.remove(index);
        self.add(&mut state, superseded(old.id));
        if matches!(old.work, Work::Lookup { .. }) {
            state.waiting.push(Waiting {
                slot: None,
                work: Work::Superseded,
                ..old
            });
        }
        Some((old.job, old.work))
    }

    fn finish(&self, job: JobId, outcome: Result<(Answer, Freshness), RequestError>) {
        let mut state = lock(&self.state);
        let Some(index) = state.waiting.iter().position(|waiting| waiting.job == job) else {
            return;
        };
        let Waiting { id, work, .. } = state.waiting.remove(index);
        if matches!(work, Work::Superseded) {
            self.has_room.notify_one();
            return;
        }
        let message = match outcome {
            Ok((answer, freshness)) => ServiceMessage::Answer { id, freshness, answer },
            Err(reason) => error(id, reason),
        };
        self.add(&mut state, message);
    }

    pub fn begin_subscription(&self, id: u64, slot: Option<String>, freshness: Freshness) {
        let mut state = lock(&self.state);
        let subscription = Subscription {
            id,
            slot,
            news: None,
            next_notice: Instant::now(),
        };
        if let Some(old) = state.subscription.replace(subscription) {
            self.add(&mut state, superseded(old.id));
        }
        let answer = Answer::Subscribed;
        self.add(&mut state, ServiceMessage::Answer { id, freshness, answer });
    }

    pub fn note_change(&self, freshness: Freshness) {
        if let Some(subscription) = &mut lock(&self.state).subscription {
            subscription.news = Some(freshness);
            self.has_message.notify_one();
        }
    }

    /// It is answered with everything there is by the time that it can begin.
    pub fn begin_live_subscription(&self, id: u64, slot: Option<String>) {
        let mut state = lock(&self.state);
        let subscription = LiveSubscription {
            id,
            slot,
            can_begin: false,
            has_news: true,
            next_notice: Instant::now(),
            known: Known::default(),
        };
        if let Some(old) = state.live.replace(subscription) {
            self.add(&mut state, superseded(old.id));
        }
        self.has_message.notify_one();
    }

    /// Returns whether there is a subscription.
    pub fn let_live_begin(&self) -> bool {
        self.change_live(|live| live.can_begin = true)
    }

    /// Returns whether there is a subscription.
    pub fn note_live_change(&self) -> bool {
        self.change_live(|live| live.has_news = true)
    }

    #[cfg(test)]
    pub fn is_waiting_for_live(&self) -> bool {
        lock(&self.state).live.as_ref().is_some_and(|live| !live.can_begin)
    }

    pub fn is_subscribed_to_live(&self) -> bool {
        let state = lock(&self.state);
        !state.has_ended && state.live.is_some()
    }

    fn change_live(&self, change: impl FnOnce(&mut LiveSubscription)) -> bool {
        let mut state = lock(&self.state);
        let live = state.live.as_mut();
        let is_subscribed = live.map(change).is_some();
        if is_subscribed {
            self.has_message.notify_one();
        }
        is_subscribed
    }

    /// Answers a request for something that happens in the background.
    fn confirm(&self, id: u64, begun: Result<(), RequestError>, answer: Answer, changes: &ChangeFeed) {
        let freshness = changes.freshness();
        self.send(match begun {
            Ok(()) => ServiceMessage::Answer { id, freshness, answer },
            Err(reason) => error(id, reason),
        });
    }

    fn refuse(&self, id: Option<u64>, error: RequestError) {
        self.send(ServiceMessage::Error { id, error });
    }

    fn send(&self, message: ServiceMessage) {
        self.add(&mut lock(&self.state), message);
    }

    fn add(&self, state: &mut State, message: ServiceMessage) {
        if !state.has_ended {
            state.messages.push_back(message);
            self.has_message.notify_one();
        }
    }

    fn end(&self) {
        lock(&self.state).has_ended = true;
        self.has_message.notify_one();
        self.has_room.notify_one();
    }

    /// Returns `false` once the connection has ended.
    fn wait_for_room(&self) -> bool {
        let is_full =
            |state: &mut State| !state.has_ended && state.waiting.len() + state.messages.len() >= MOST_UNFINISHED;
        let state = self.has_room.wait_while(lock(&self.state), is_full);
        !state.unwrap_or_else(PoisonError::into_inner).has_ended
    }

    fn write_messages(&self, services: &Services) {
        while let Some(next) = self.next() {
            let message = match next {
                Next::Message(message) => message,
                Next::Live { id, known } => match self.live_message(id, known, &services.live) {
                    Some(message) => message,
                    None => continue,
                },
            };
            let is_stopping = matches!(message, ServiceMessage::Stopping { .. });
            let frame = match (Frame::new(&message), message) {
                (Err(FrameError::TooLarge), ServiceMessage::Answer { id, .. } | ServiceMessage::Live { id, .. }) => {
                    Frame::new(&error(id, RequestError::AnswerTooLarge))
                }
                (frame, _) => frame,
            };
            if !frame.is_ok_and(|frame| frame.write(&mut &self.stream).is_ok()) {
                return self.close();
            }
            // Only now, because the connection may be cut short as soon as the service stops.
            if is_stopping {
                services.stopper.stop();
            }
        }
    }

    /// `None` if there is nothing new to the client after all.
    fn live_message(&self, id: u64, mut known: Known, feed: &LiveFeed) -> Option<ServiceMessage> {
        let is_first = !known.has_begun();
        let update = feed.update(&mut known);
        if let Some(live) = lock(&self.state).live.as_mut().filter(|live| live.id == id) {
            live.known = known;
        }
        let has_news = is_first || update != LiveUpdate::default();
        has_news.then_some(ServiceMessage::Live { id, update })
    }

    /// Waits for something to tell the client, or returns `None` once the connection has ended.
    fn next(&self) -> Option<Next> {
        let mut state = lock(&self.state);
        loop {
            if let Some(message) = state.messages.pop_front() {
                self.has_room.notify_one();
                return Some(Next::Message(message));
            }
            if state.has_ended {
                return None;
            }
            let now = Instant::now();
            let State { subscription, live, .. } = &mut *state;
            let of_changes = subscription.as_mut().and_then(|subscription| subscription.notice(now));
            let of_changes = match of_changes {
                Some(Notice::Due(message)) => return Some(Next::Message(message)),
                Some(Notice::In(time)) => Some(time),
                None => None,
            };
            let of_live = match live.as_mut().and_then(|live| live.notice(now)) {
                Some(Notice::Due(next)) => return Some(next),
                Some(Notice::In(time)) => Some(time),
                None => None,
            };
            state = match of_changes.into_iter().chain(of_live).min() {
                Some(time) => {
                    let waited = self.has_message.wait_timeout(state, time);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
                None => self.has_message.wait(state).unwrap_or_else(PoisonError::into_inner),
            };
        }
    }
}

enum Notice<T> {
    Due(T),
    In(Duration),
}

impl Subscription {
    fn notice(&mut self, now: Instant) -> Option<Notice<ServiceMessage>> {
        if self.next_notice > now {
            return self.news.map(|_| Notice::In(self.next_notice - now));
        }
        let freshness = self.news.take()?;
        self.next_notice = now + TIME_BETWEEN_NOTICES;
        Some(Notice::Due(ServiceMessage::Changed { id: self.id, freshness }))
    }
}

impl LiveSubscription {
    fn notice(&mut self, now: Instant) -> Option<Notice<Next>> {
        if !self.can_begin || !self.has_news {
            return None;
        }
        if self.next_notice > now {
            return Some(Notice::In(self.next_notice - now));
        }
        self.has_news = false;
        self.next_notice = now + TIME_BETWEEN_LIVE_UPDATES;
        Some(Notice::Due(Next::Live {
            id: self.id,
            known: mem::take(&mut self.known),
        }))
    }
}

fn error(id: u64, error: RequestError) -> ServiceMessage {
    ServiceMessage::Error { id: Some(id), error }
}

fn superseded(id: u64) -> ServiceMessage {
    error(id, RequestError::Superseded)
}

fn answer_of(outcome: Outcome, is_importing: bool) -> Result<(Answer, Freshness), RequestError> {
    let supervisor::Answered { answer, changed_at } = outcome?;
    let answer = match answer {
        worker::Answer::Overview(overview) => Answer::Overview(overview),
        worker::Answer::Report(report) => Answer::Report(report),
        worker::Answer::Sessions(page) => Answer::Sessions(page),
        worker::Answer::Tool(tool) => Answer::Tool(tool),
        worker::Answer::Efficiency(efficiency) => Answer::Efficiency(efficiency),
        _ => return Err(RequestError::AnalyticsFailed),
    };
    let freshness = Freshness {
        changed_at,
        is_importing,
    };
    Ok((answer, freshness))
}

impl From<supervisor::RequestError> for RequestError {
    fn from(error: supervisor::RequestError) -> Self {
        use supervisor::RequestError as Supervised;

        match error {
            Supervised::Preparing => Self::Preparing,
            Supervised::TimedOut => Self::TimedOut,
            Supervised::Failed(Failure::SqliteDatabase) => Self::AnalyticsBlocked,
            Supervised::Crashed | Supervised::InvalidReply | Supervised::NotStarted(_) | Supervised::Failed(_) => {
                Self::AnalyticsFailed
            }
            Supervised::Refused(refusal) => refused(&refusal),
            Supervised::TooLarge => Self::RequestTooLarge,
            Supervised::Unsupervised => Self::Stopping,
        }
    }
}

fn refused(refusal: &Refusal) -> RequestError {
    match refusal {
        Refusal::AnswerTooLarge => RequestError::AnswerTooLarge,
        Refusal::UnknownTimeZone => RequestError::UnknownTimeZone,
        Refusal::DatesOutOfOrder => RequestError::DatesOutOfOrder,
        Refusal::PeriodTooLong => RequestError::PeriodTooLong,
        Refusal::DateOutOfRange => RequestError::DateOutOfRange,
        Refusal::GroupNotFound => RequestError::GroupNotFound,
        Refusal::TotalTooLarge => RequestError::TotalTooLarge,
        _ => RequestError::AnalyticsFailed,
    }
}

#[cfg(test)]
mod tests {
    use lustrum_protocol::connection::Listener;

    use super::*;

    #[test]
    fn a_session_is_no_longer_wanted_once_something_else_has_its_slot() {
        let folder = tempfile::tempdir().unwrap();
        let listener = Listener::open(folder.path()).unwrap();
        let _client = Stream::connect(folder.path()).unwrap();
        let connection = Connection::new(1, listener.accept().unwrap());
        let job = JobId::new();
        lock(&connection.state).waiting.push(Waiting {
            job,
            id: 1,
            slot: Some("page".to_owned()),
            work: Work::Lookup { sync: None },
        });
        assert!(connection.is_waiting_for(job));

        connection.free("page");

        assert!(!connection.is_waiting_for(job));
    }

    #[test]
    fn notices_of_changes_are_at_least_half_a_second_apart() {
        let start = Instant::now();
        let after = |milliseconds| start + Duration::from_millis(milliseconds);
        let mut subscription = Subscription {
            id: 3,
            slot: None,
            news: None,
            next_notice: start,
        };
        let mut notice = |news: Option<i64>, now| {
            if news.is_some() {
                subscription.news = Some(Freshness {
                    changed_at: news,
                    is_importing: false,
                });
            }
            match subscription.notice(now) {
                Some(Notice::Due(ServiceMessage::Changed { id: 3, freshness })) => Ok(freshness.changed_at),
                Some(Notice::In(time)) => Err(Some(time.as_millis())),
                None => Err(None),
                Some(Notice::Due(other)) => panic!("{other:?}"),
            }
        };

        assert_eq!(notice(None, after(0)), Err(None));
        assert_eq!(notice(Some(1), after(100)), Ok(Some(1)));
        assert_eq!(notice(None, after(200)), Err(None));
        assert_eq!(notice(Some(2), after(300)), Err(Some(300)));
        assert_eq!(notice(Some(3), after(599)), Err(Some(1)));
        assert_eq!(notice(None, after(600)), Ok(Some(3)));
        assert_eq!(notice(None, after(5_000)), Err(None));
        assert_eq!(notice(Some(4), after(5_000)), Ok(Some(4)));
    }

    #[test]
    fn live_updates_are_at_least_a_quarter_of_a_second_apart() {
        let start = Instant::now();
        let mut subscription = LiveSubscription {
            id: 3,
            slot: None,
            can_begin: true,
            has_news: false,
            next_notice: start,
            known: Known::default(),
        };
        let mut notice = |has_news: bool, milliseconds| {
            subscription.has_news |= has_news;
            match subscription.notice(start + Duration::from_millis(milliseconds)) {
                Some(Notice::Due(_)) => Some(0),
                Some(Notice::In(time)) => Some(time.as_millis()),
                None => None,
            }
        };

        assert_eq!(notice(true, 100), Some(0));
        assert_eq!(notice(false, 200), None);
        assert_eq!(notice(true, 200), Some(150));
        assert_eq!(notice(true, 349), Some(1));
        assert_eq!(notice(false, 350), Some(0));
        assert_eq!(notice(false, 5_000), None);
    }
}
