//! Takes the place of the service in tests, and answers when it is told to. Nothing here waits for real time.

use std::{
    collections::VecDeque,
    future,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use async_channel::{Receiver, Sender};
use futures_lite::{StreamExt, future::Boxed, stream};
use gpui_kit::{App, TestAppContext};
use jiff::ZonedDateTime;
use lustrum_model::{LiveSessionUpdate, LiveUpdate, ServiceStatus};
use lustrum_protocol::{Answer, ClientError, Fresh, Freshness, Request, RequestError, ServiceError};

use super::{Answering, Connector, Data, Link, Surroundings, Told, to_the_system};

#[path = "../../../lustrum-format/src/problems/healthy.rs"]
mod healthy;

pub use healthy::healthy;

/// 2026-12-29, 12:00 in London.
pub const NOON: &str = "2026-12-29T12:00:00+00:00[Europe/London]";

pub const VERSION: &str = "0.2.0";

/// A service that runs, has nothing to report, and leaves every question but that for its status to the test.
#[derive(Clone, Default)]
pub struct StandIn(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    attempts: usize,
    refusals: VecDeque<Refusal>,
    is_away: bool,
    waits_to_connect: Vec<Sender<()>>,
    is_slow_to_connect: bool,
    is_silent: bool,
    is_silent_once_connected: bool,
    unanswered: Vec<Sender<Result<Fresh<Answer>, ClientError>>>,
    is_other_program: bool,
    status: Option<ServiceStatus>,
    freshness: Option<Freshness>,
    asked: VecDeque<Asked>,
    /// Apart from the others, because the app asks for one whenever it opens.
    asked_for_overview: VecDeque<Asked>,
    slots: Vec<String>,
    changes: Vec<Sender<Result<Freshness, ClientError>>>,
    running: Vec<LiveSessionUpdate>,
    live: Vec<Sender<Result<LiveUpdate, ClientError>>>,
    /// The connections that have ended, of which there is only ever one at a time.
    ended: usize,
}

type Refusal = Box<dyn Fn() -> ServiceError + Send>;

/// A question that waits for its answer.
pub struct Asked {
    pub request: Request,
    pub slot: String,
    answer: Sender<Result<Fresh<Answer>, ClientError>>,
}

impl Asked {
    pub fn answer(self, answer: Answer, freshness: Freshness) {
        let value = answer;
        // Whoever asked may have lost interest.
        let _ = self.answer.try_send(Ok(Fresh { freshness, value }));
    }

    pub fn refuse(self, error: RequestError) {
        let _ = self.answer.try_send(Err(error.into()));
    }

    pub fn is_awaited(&self) -> bool {
        !self.answer.is_closed()
    }
}

pub fn as_of(changed_at: i64) -> Freshness {
    Freshness {
        changed_at: Some(changed_at),
        is_importing: false,
    }
}

impl StandIn {
    /// What the app, which is then of [`VERSION`], gets instead of a service, at [`NOON`] and without a folder of its own.
    pub fn surroundings(&self) -> Surroundings {
        Surroundings {
            version: VERSION,
            connector: self.connector(),
            clock: Arc::new(|| NOON.parse().unwrap()),
            instant: Arc::new(|| NOON.parse().unwrap()),
            state_folder: Arc::new(|| None),
            send_out: to_the_system,
        }
    }

    pub fn data(&self, cx: &mut App) -> Data {
        Data::new(self.surroundings(), cx)
    }

    fn connector(&self) -> Connector {
        let service = self.clone();
        Arc::new(move || {
            let service = service.clone();
            Box::pin(async move {
                let wait = service.begin_to_connect();
                if let Some(wait) = wait {
                    let _ = wait.recv().await;
                }
                let state = &mut *service.lock();
                match state.refusals.pop_front() {
                    Some(refusal) => Err(refusal()),
                    None if state.is_away => Err(ServiceError::Unreachable),
                    None => {
                        let service = service.clone();
                        let connection = state.ended;
                        Ok(Arc::new(Connected { service, connection }) as Arc<dyn Link>)
                    }
                }
            }) as Boxed<_>
        })
    }

    fn begin_to_connect(&self) -> Option<Receiver<()>> {
        let mut state = self.lock();
        state.attempts += 1;
        state.is_slow_to_connect.then(|| {
            let (sender, receiver) = async_channel::bounded(1);
            state.waits_to_connect.push(sender);
            receiver
        })
    }

    pub fn attempts(&self) -> usize {
        self.lock().attempts
    }

    /// Fails one attempt to connect. Of several, each fails one.
    pub fn refuse_to_connect(&self, error: impl Fn() -> ServiceError + Send + 'static) {
        self.lock().refusals.push_back(Box::new(error));
    }

    /// Leaves attempts to connect open until [`let_connect`](Self::let_connect).
    pub fn be_slow_to_connect(&self) {
        self.lock().is_slow_to_connect = true;
    }

    pub fn let_connect(&self) {
        let mut state = self.lock();
        state.is_slow_to_connect = false;
        state.waits_to_connect.clear();
    }

    /// Ends every connection, and refuses new ones until [`come_back`](Self::come_back).
    pub fn go_away(&self) {
        let mut state = self.lock();
        state.is_away = true;
        state.ended += 1;
        state.asked.clear();
        state.asked_for_overview.clear();
        state.unanswered.clear();
        state.changes.clear();
        state.live.clear();
    }

    pub fn come_back(&self) {
        self.lock().is_away = false;
    }

    pub fn restart(&self) {
        self.go_away();
        self.come_back();
    }

    pub fn upgrade(&self) {
        self.lock().is_other_program = true;
    }

    /// Still accepts connections, but gives nothing that it has in memory.
    pub fn fall_silent(&self) {
        self.lock().is_silent = true;
    }

    /// Gives its status to whoever connects, but not after that.
    pub fn fall_silent_once_connected(&self) {
        self.lock().is_silent_once_connected = true;
    }

    pub fn speak_again(&self) {
        self.lock().is_silent = false;
    }

    /// The slots of everything that was asked but the status, whether or not it was answered.
    pub fn slots(&self) -> Vec<String> {
        self.lock().slots.clone()
    }

    #[track_caller]
    pub fn next(&self) -> Asked {
        self.lock().asked.pop_front().expect("something was asked")
    }

    /// Takes every question that waits and is wanted, the oldest first.
    pub fn take(&self, is_wanted: impl Fn(&Request) -> bool) -> Vec<Asked> {
        let state = &mut *self.lock();
        let (wanted, others) = state.asked.drain(..).partition(|asked| is_wanted(&asked.request));
        state.asked = others;
        Vec::from_iter::<VecDeque<Asked>>(wanted)
    }

    /// The latest question for an overview, which takes the place of those before.
    #[track_caller]
    pub fn next_overview(&self) -> Asked {
        let asked = self.lock().asked_for_overview.drain(..).next_back();
        asked.expect("an overview was asked for")
    }

    pub fn is_asked_for_overview(&self) -> bool {
        !self.lock().asked_for_overview.is_empty()
    }

    /// Whether every question but those for an overview has been taken.
    pub fn is_asked_nothing(&self) -> bool {
        self.lock().asked.is_empty()
    }

    pub fn tell(&self, freshness: Freshness) {
        let state = &mut *self.lock();
        state.freshness = Some(freshness);
        state.changes.retain(|client| client.try_send(Ok(freshness)).is_ok());
    }

    pub fn set_status(&self, status: ServiceStatus) {
        self.lock().status = Some(status);
        self.tell(self.freshness());
    }

    /// Changes the status without a word, as the progress of an import does.
    pub fn set_status_quietly(&self, status: ServiceStatus) {
        self.lock().status = Some(status);
    }

    fn freshness(&self) -> Freshness {
        self.lock().freshness.unwrap_or_else(|| as_of(0))
    }

    pub fn followers_of_live(&self) -> usize {
        self.lock().live.iter().filter(|client| !client.is_closed()).count()
    }

    pub fn tell_live(&self, update: &LiveUpdate) {
        let state = &mut *self.lock();
        let is_replaced = |session: &LiveSessionUpdate| {
            let key = &session.summary.session;
            update.ended.contains(key) || update.sessions.iter().any(|session| session.summary.session == *key)
        };
        state.running.retain(|session| !is_replaced(session));
        state.running.extend(update.sessions.iter().cloned());
        state.live.retain(|client| client.try_send(Ok(update.clone())).is_ok());
    }

    pub fn end_live(&self) {
        self.lock().live.clear();
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }
}

struct Connected {
    service: StandIn,
    connection: usize,
}

impl Connected {
    fn state(&self) -> Option<MutexGuard<'_, State>> {
        let state = self.service.lock();
        (state.ended == self.connection).then_some(state)
    }
}

impl Link for Connected {
    fn program_version(&self) -> String {
        let is_other = self.service.lock().is_other_program;
        if is_other { "0.1.1" } else { "0.1.0" }.to_owned()
    }

    fn ask(&self, request: Request, slot: &str) -> Answering {
        let freshness = self.service.freshness();
        let Some(mut state) = self.state() else {
            return Box::pin(future::ready(Err(ClientError::Disconnected)));
        };
        let (answer, answers) = async_channel::bounded(1);
        let answering = async move { answers.recv().await.unwrap_or(Err(ClientError::Disconnected)) };
        if request == Request::Status {
            if state.is_silent || state.is_silent_once_connected && slot != "greeting" {
                state.unanswered.push(answer);
                return Box::pin(answering);
            }
            let status = state.status.clone().unwrap_or_else(healthy);
            let value = Answer::Status(Box::new(status));
            return Box::pin(future::ready(Ok(Fresh { freshness, value })));
        }
        state.slots.push(slot.to_owned());
        // It only wakes the analytics.
        if slot != "analytics" {
            let slot = slot.to_owned();
            let asked = if matches!(request, Request::Overview(_)) {
                &mut state.asked_for_overview
            } else {
                &mut state.asked
            };
            asked.push_back(Asked { request, slot, answer });
        }
        Box::pin(answering)
    }

    fn changes(&self) -> Told<Freshness> {
        let freshness = self.service.freshness();
        let (sender, changes) = async_channel::unbounded();
        if let Some(mut state) = self.state() {
            if !state.is_silent {
                sender.try_send(Ok(freshness)).unwrap();
            }
            state.changes.push(sender);
        }
        until_it_ends(changes)
    }

    fn live(&self) -> Told<LiveUpdate> {
        let (sender, updates) = async_channel::unbounded();
        if let Some(mut state) = self.state() {
            let first = LiveUpdate {
                sessions: state.running.clone(),
                ended: Vec::new(),
            };
            if !state.is_silent {
                sender.try_send(Ok(first)).unwrap();
            }
            state.live.push(sender);
        }
        until_it_ends(updates)
    }
}

fn until_it_ends<T: Send + 'static>(messages: Receiver<Result<T, ClientError>>) -> Told<T> {
    let end = stream::once(Err(ClientError::Disconnected));
    Box::pin(Box::pin(messages).chain(end))
}

/// A clock that only the test moves.
#[derive(Clone)]
pub struct SetClock(Arc<Mutex<ZonedDateTime>>);

impl SetClock {
    pub fn at(time: &str) -> Self {
        Self(Arc::new(Mutex::new(time.parse().unwrap())))
    }

    pub fn set(&self, time: &str) {
        *self.0.lock().unwrap() = time.parse().unwrap();
    }

    pub fn advance(&self, by: std::time::Duration) {
        let time = &mut *self.0.lock().unwrap();
        *time = time.checked_add(by).unwrap();
    }

    pub fn clock(&self) -> super::Clock {
        let time = self.0.clone();
        Arc::new(move || time.lock().unwrap().clone())
    }

    pub fn instant(&self) -> super::Instants {
        let time = self.0.clone();
        Arc::new(move || time.lock().unwrap().timestamp())
    }
}

pub fn in_folder(folder: PathBuf) -> super::StateFolder {
    Arc::new(move || Some(folder.clone()))
}

/// Lets time pass, and everything happen that is due by then.
pub fn pass(time: std::time::Duration, cx: &TestAppContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(time);
    cx.run_until_parked();
}
