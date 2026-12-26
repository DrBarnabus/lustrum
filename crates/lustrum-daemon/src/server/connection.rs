use std::{
    collections::VecDeque,
    io, mem,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

use lustrum_protocol::{
    Answer, ClientMessage, Freshness, Hello, MAX_REQUEST_BYTES, Request, RequestError, ServiceMessage,
    connection::Stream,
    frame::{self, Frame, FrameError},
};
use lustrum_query::worker::{self, Failure, Refusal};
use serde::Deserialize;

use super::Services;
use crate::{
    Stopper, reindex,
    supervisor::{self, JobId, Outcome},
};

/// With this many requests that haven't been answered in full, no more are read. That limits what one client can make
/// this process remember.
pub const MOST_UNFINISHED: usize = 16;
pub const TIME_BETWEEN_NOTICES: Duration = Duration::from_millis(500);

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
}

#[derive(Debug)]
struct Subscription {
    id: u64,
    slot: Option<String>,
    /// How fresh the data is, if the client hasn't been told of it.
    news: Option<Freshness>,
    next_notice: Instant,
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
        self.lock().is_greeted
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
        self.lock().is_greeted = true;
        let (writing, stopper) = (Arc::clone(self), services.stopper.clone());
        let writer = thread::Builder::new()
            .name("answers".to_owned())
            .spawn(move || writing.write_messages(&stopper))?;
        self.read_requests(&client, services);
        let waiting = mem::take(&mut self.lock().waiting);
        for waiting in waiting {
            services.analytics.cancel(waiting.job);
        }
        self.end();
        let _ = writer.join();
        if self.lock().must_stop {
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
        if let Some(job) = slot.as_deref().and_then(|slot| self.free(slot)) {
            services.analytics.cancel(job);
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
            Request::Tools(request) => worker::Request::Tools(request),
            Request::Efficiency(request) => worker::Request::Efficiency(request),
            Request::SubscribeToChanges => return services.changes.subscribe(self, id, slot),
            Request::Reindex(request) => {
                let freshness = services.changes.freshness();
                return self.send(
                    match reindex::begin(request, &services.status, &services.changes, &services.rereader) {
                        Ok(()) => ServiceMessage::Answer {
                            id,
                            freshness,
                            answer: Answer::Reindexing,
                        },
                        Err(reason) => error(id, reason),
                    },
                );
            }
            Request::Stop => {
                self.lock().must_stop = true;
                return self.send(ServiceMessage::Stopping { id });
            }
        };
        let job = JobId::new();
        self.lock().waiting.push(Waiting { job, id, slot });
        let connection = Arc::downgrade(self);
        let changes = Arc::clone(&services.changes);
        // An import that began or ended meanwhile may have been under way when the data was read.
        let was_importing = changes.freshness().is_importing;
        services
            .analytics
            .ask(job, Some(self.number), &request, move |outcome| {
                if let Some(connection) = connection.upgrade() {
                    let is_importing = was_importing || changes.freshness().is_importing;
                    connection.finish(job, outcome, is_importing);
                }
            });
    }

    /// Ends what was asked in the slot before, and returns the job that isn't needed for it any more.
    fn free(&self, slot: &str) -> Option<JobId> {
        let mut state = self.lock();
        if let Some(old) = state.subscription.take_if(|old| old.slot.as_deref() == Some(slot)) {
            self.add(&mut state, superseded(old.id));
        }
        let index = state.waiting.iter().position(|old| old.slot.as_deref() == Some(slot))?;
        let old = state.waiting.remove(index);
        self.add(&mut state, superseded(old.id));
        Some(old.job)
    }

    fn finish(&self, job: JobId, outcome: Outcome, is_importing: bool) {
        let mut state = self.lock();
        let Some(index) = state.waiting.iter().position(|waiting| waiting.job == job) else {
            return;
        };
        let id = state.waiting.remove(index).id;
        let message = match outcome {
            Ok(answered) => match answer_of(answered.answer) {
                Some(answer) => ServiceMessage::Answer {
                    id,
                    freshness: Freshness {
                        changed_at: answered.changed_at,
                        is_importing,
                    },
                    answer,
                },
                None => error(id, RequestError::AnalyticsFailed),
            },
            Err(reason) => error(id, reason.into()),
        };
        self.add(&mut state, message);
    }

    pub fn begin_subscription(&self, id: u64, slot: Option<String>, freshness: Freshness) {
        let mut state = self.lock();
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
        if let Some(subscription) = &mut self.lock().subscription {
            subscription.news = Some(freshness);
            self.has_message.notify_one();
        }
    }

    fn refuse(&self, id: Option<u64>, error: RequestError) {
        self.send(ServiceMessage::Error { id, error });
    }

    fn send(&self, message: ServiceMessage) {
        self.add(&mut self.lock(), message);
    }

    fn add(&self, state: &mut State, message: ServiceMessage) {
        if !state.has_ended {
            state.messages.push_back(message);
            self.has_message.notify_one();
        }
    }

    fn end(&self) {
        self.lock().has_ended = true;
        self.has_message.notify_one();
        self.has_room.notify_one();
    }

    /// Returns `false` once the connection has ended.
    fn wait_for_room(&self) -> bool {
        let is_full =
            |state: &mut State| !state.has_ended && state.waiting.len() + state.messages.len() >= MOST_UNFINISHED;
        let state = self.has_room.wait_while(self.lock(), is_full);
        !state.unwrap_or_else(PoisonError::into_inner).has_ended
    }

    fn write_messages(&self, stopper: &Stopper) {
        while let Some(message) = self.next_message() {
            let is_stopping = matches!(message, ServiceMessage::Stopping { .. });
            let frame = match (Frame::new(&message), message) {
                (Err(FrameError::TooLarge), ServiceMessage::Answer { id, .. }) => {
                    Frame::new(&error(id, RequestError::AnswerTooLarge))
                }
                (frame, _) => frame,
            };
            if !frame.is_ok_and(|frame| frame.write(&mut &self.stream).is_ok()) {
                return self.close();
            }
            // Only now, because the connection may be cut short as soon as the service stops.
            if is_stopping {
                stopper.stop();
            }
        }
    }

    /// Waits for something to tell the client, or returns `None` once the connection has ended.
    fn next_message(&self) -> Option<ServiceMessage> {
        let mut state = self.lock();
        loop {
            if let Some(message) = state.messages.pop_front() {
                self.has_room.notify_one();
                return Some(message);
            }
            if state.has_ended {
                return None;
            }
            let now = Instant::now();
            let subscription = state.subscription.as_mut();
            state = match subscription.and_then(|subscription| subscription.notice(now)) {
                Some(Notice::Due(message)) => return Some(message),
                Some(Notice::In(time)) => {
                    let waited = self.has_message.wait_timeout(state, time);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
                None => self.has_message.wait(state).unwrap_or_else(PoisonError::into_inner),
            };
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

enum Notice {
    Due(ServiceMessage),
    In(Duration),
}

impl Subscription {
    fn notice(&mut self, now: Instant) -> Option<Notice> {
        if self.next_notice > now {
            return self.news.map(|_| Notice::In(self.next_notice - now));
        }
        let freshness = self.news.take()?;
        self.next_notice = now + TIME_BETWEEN_NOTICES;
        Some(Notice::Due(ServiceMessage::Changed { id: self.id, freshness }))
    }
}

fn error(id: u64, error: RequestError) -> ServiceMessage {
    ServiceMessage::Error { id: Some(id), error }
}

fn superseded(id: u64) -> ServiceMessage {
    error(id, RequestError::Superseded)
}

fn answer_of(answer: worker::Answer) -> Option<Answer> {
    match answer {
        worker::Answer::Overview(overview) => Some(Answer::Overview(overview)),
        worker::Answer::Report(report) => Some(Answer::Report(report)),
        worker::Answer::Sessions(page) => Some(Answer::Sessions(page)),
        worker::Answer::Tools(tools) => Some(Answer::Tools(tools)),
        worker::Answer::Efficiency(efficiency) => Some(Answer::Efficiency(efficiency)),
        _ => None,
    }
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
    use super::*;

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
}
