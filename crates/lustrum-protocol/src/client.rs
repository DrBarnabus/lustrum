use std::{
    collections::{HashMap, VecDeque},
    fmt, iter,
    marker::PhantomData,
    mem,
    path::Path,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicU64, Ordering::Relaxed},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

use async_channel::{Receiver, RecvError, Sender};
use lustrum_model::{
    Efficiency, EfficiencyRequest, FilterOptions, FindSessionsRequest, FoundSession, ListedPrice, LiveUpdate, Overview,
    OverviewRequest, PricesRequest, Project, ReindexRequest, Report, ReportRequest, ServiceStatus, SessionDetail,
    SessionPage, SessionRequest, SessionsRequest, ToolDetail, ToolRequest,
};

use crate::{
    Answer, ClientMessage, Freshness, Hello, MAX_REQUEST_BYTES, Request, RequestError, ServiceMessage,
    connection::{ConnectError, Stream},
    frame::{self, Frame, FrameError, MAX_FRAME_BYTES},
};

/// How long a service that works needs at most to say hello, however busy it is.
const HELLO_LIMIT: Duration = Duration::from_secs(5);
const ROOM_LIMIT: Duration = Duration::from_millis(100);
/// It may have to finish a large transaction first.
const STOP_LIMIT: Duration = Duration::from_secs(30);
/// Many more than anyone needs at once, so with this many the service has long stopped reading.
const MOST_UNSENT: usize = 256;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClientError {
    #[error(transparent)]
    Connect(#[from] ConnectError),
    #[error("the service that runs is {0}, but this program is {own}. Upgrade or restart the older one", own = Hello::own())]
    OtherVersion(Hello),
    #[error(transparent)]
    Refused(#[from] RequestError),
    #[error("the connection to the service was lost. Try again")]
    Disconnected,
    #[error(
        "the service doesn't respond. It may be updating its database, so try again in a moment. If this goes on for \
         several minutes, end the process lustrumd"
    )]
    TimedOut,
    #[error("the service doesn't respond, and too many requests wait to be sent to it. Try again in a moment")]
    TooManyUnsent,
    #[error("the service sent something that isn't an answer")]
    InvalidAnswer,
}

impl ClientError {
    /// Whether the same may succeed on a new connection.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Refused(error) => error.is_retryable(),
            Self::Connect(ConnectError::NotRunning | ConnectError::Busy)
            | Self::Disconnected
            | Self::TimedOut
            | Self::TooManyUnsent => true,
            Self::Connect(_) | Self::OtherVersion(_) | Self::InvalidAnswer => false,
        }
    }
}

impl From<FrameError> for ClientError {
    fn from(error: FrameError) -> Self {
        match error {
            FrameError::Truncated | FrameError::Io(_) => Self::Disconnected,
            FrameError::TooLarge | FrameError::Malformed => Self::InvalidAnswer,
        }
    }
}

/// Why nothing more can be sent or received.
#[derive(Debug, Clone, Copy)]
enum End {
    Disconnected,
    InvalidAnswer,
    SentAway(RequestError),
}

impl From<End> for ClientError {
    fn from(end: End) -> Self {
        match end {
            End::Disconnected => Self::Disconnected,
            End::InvalidAnswer => Self::InvalidAnswer,
            End::SentAway(error) => error.into(),
        }
    }
}

type Received = Result<ServiceMessage, End>;

/// A connection to the service, which can answer several requests at once.
///
/// Asking never waits for the service. A request that can't be sent yet waits in line, unless a newer one in its slot takes
/// its place. If too many wait, further ones are refused with [`ClientError::TooManyUnsent`]. Dropping the client ends
/// everything that hasn't been answered, and what hasn't been sent never is.
#[derive(Debug)]
pub struct Client {
    service: Hello,
    connection: Arc<Connection>,
}

#[derive(Debug)]
struct Connection {
    stream: Stream,
    last_id: AtomicU64,
    state: Mutex<State>,
    can_go_on: Condvar,
}

/// Never locked while something is read or written, nor while an answer is passed on, because that can run code of the
/// caller, which may ask something else.
#[derive(Debug, Default)]
struct State {
    /// At most one of each slot.
    unsent: VecDeque<Unsent>,
    /// Everything that can still be answered, whether or not it has been sent.
    waiting: HashMap<u64, Sender<Received>>,
    end: Option<End>,
}

#[derive(Debug)]
struct Unsent {
    id: u64,
    slot: Option<String>,
    frame: Frame,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fresh<T> {
    pub freshness: Freshness,
    pub value: T,
}

/// A service of any version, which has said hello.
#[derive(Debug)]
pub struct Greeted {
    pub service: Hello,
    stream: Stream,
}

impl Greeted {
    /// Gives up sooner than [`Client::connect`] if the service has no room.
    pub fn connect(state_folder: &Path) -> Result<Self, ClientError> {
        Self::greet(HELLO_LIMIT, Stream::connect_within(ROOM_LIMIT, state_folder)?)
    }

    fn greet(limit: Duration, stream: Stream) -> Result<Self, ClientError> {
        let service = within(limit, &stream, || Ok(Hello::exchange(&stream)?))?;
        Ok(Self { service, stream })
    }

    pub fn into_client(self) -> Result<Client, ClientError> {
        let Self { service, stream } = self;
        if !service.is_compatible() {
            return Err(ClientError::OtherVersion(service));
        }
        let connection = Arc::new(Connection {
            stream,
            last_id: AtomicU64::new(0),
            state: Mutex::default(),
            can_go_on: Condvar::new(),
        });
        let client = Client { service, connection };
        // In this order, because the end of the first one ends the other.
        client.start("answers", Connection::receive)?;
        client.start("requests", Connection::send_unsent)?;
        Ok(client)
    }

    /// Waits until the service has released its locks.
    pub fn stop(self) -> Result<(), ClientError> {
        self.stop_within(STOP_LIMIT)
    }

    fn stop_within(self, limit: Duration) -> Result<(), ClientError> {
        within(limit, &self.stream, || stop(&self.stream))
    }
}

impl Client {
    /// The state folder is the one that the service has its lock in.
    pub fn connect(state_folder: &Path) -> Result<Self, ClientError> {
        Self::connect_within(HELLO_LIMIT, state_folder)
    }

    fn connect_within(limit: Duration, state_folder: &Path) -> Result<Self, ClientError> {
        Greeted::greet(limit, Stream::connect(state_folder)?)?.into_client()
    }

    fn start(&self, name: &str, work: fn(&Connection)) -> Result<(), ConnectError> {
        let connection = Arc::clone(&self.connection);
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || work(&connection))?;
        Ok(())
    }

    pub fn service(&self) -> &Hello {
        &self.service
    }

    pub fn status(&self) -> Result<Pending<ServiceStatus>, ClientError> {
        self.ask_for(Request::Status, None)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn overview(&self, request: OverviewRequest, slot: Option<&str>) -> Result<Pending<Overview>, ClientError> {
        self.ask_for(Request::Overview(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn report(&self, request: ReportRequest, slot: Option<&str>) -> Result<Pending<Report>, ClientError> {
        self.ask_for(Request::Report(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn sessions(&self, request: SessionsRequest, slot: Option<&str>) -> Result<Pending<SessionPage>, ClientError> {
        self.ask_for(Request::Sessions(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn session(&self, request: SessionRequest, slot: Option<&str>) -> Result<Pending<SessionDetail>, ClientError> {
        self.ask_for(Request::Session(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn tool(&self, request: ToolRequest, slot: Option<&str>) -> Result<Pending<ToolDetail>, ClientError> {
        self.ask_for(Request::Tool(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn efficiency(
        &self,
        request: EfficiencyRequest,
        slot: Option<&str>,
    ) -> Result<Pending<Efficiency>, ClientError> {
        self.ask_for(Request::Efficiency(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    ///
    /// Until this start's prices are stored, it is refused with [`RequestError::Preparing`]. Ask again after a moment,
    /// because no change need be told of when that ends.
    pub fn prices(&self, request: PricesRequest, slot: Option<&str>) -> Result<Pending<Vec<ListedPrice>>, ClientError> {
        self.ask_for(Request::Prices(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn projects(&self, slot: Option<&str>) -> Result<Pending<Vec<Project>>, ClientError> {
        self.ask_for(Request::Projects, slot)
    }

    /// It looks at every model call, so it isn't meant to be asked at every change.
    ///
    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn filter_options(&self, slot: Option<&str>) -> Result<Pending<FilterOptions>, ClientError> {
        self.ask_for(Request::FilterOptions, slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn find_sessions(
        &self,
        request: FindSessionsRequest,
        slot: Option<&str>,
    ) -> Result<Pending<Vec<FoundSession>>, ClientError> {
        self.ask_for(Request::FindSessions(request), slot)
    }

    /// Everything that is stored after the first notice is told of. A second subscription of the same client ends the first.
    pub fn subscribe_to_changes(&self) -> Result<Changes, ClientError> {
        let messages = self.connection.ask(Request::SubscribeToChanges, None)?;
        Ok(Changes { messages })
    }

    /// A second subscription of the same client ends the first.
    pub fn subscribe_to_live(&self) -> Result<Live, ClientError> {
        let slot = format!("live {}", self.connection.last_id.fetch_add(1, Relaxed));
        let messages = self.connection.ask(Request::SubscribeToLive, Some(&slot))?;
        Ok(Live {
            messages,
            slot,
            connection: Arc::downgrade(&self.connection),
        })
    }

    /// Answered once it is accepted. It is carried out in the background, and forgotten if the service stops before it has
    /// ended.
    pub fn reindex(&self, request: ReindexRequest) -> Result<Pending<()>, ClientError> {
        self.ask_for(Request::Reindex(request), None)
    }

    /// Has newer prices downloaded in the background, and is answered once that has begun.
    pub fn update_prices(&self) -> Result<Pending<()>, ClientError> {
        self.ask_for(Request::UpdatePrices, None)
    }

    /// Asks for anything that is answered once, so not for a subscription. If something else is still being asked in the same
    /// slot, that ends with [`RequestError::Superseded`].
    pub fn ask(&self, request: Request, slot: Option<&str>) -> Result<Pending<Answer>, ClientError> {
        self.ask_for(request, slot)
    }

    fn ask_for<T: FromAnswer>(&self, request: Request, slot: Option<&str>) -> Result<Pending<T>, ClientError> {
        let messages = self.connection.ask(request, slot)?;
        Ok(Pending {
            messages,
            answer: PhantomData,
        })
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.connection.stream.close();
    }
}

impl Connection {
    fn ask(&self, request: Request, slot: Option<&str>) -> Result<Receiver<Received>, ClientError> {
        let id = self.last_id.fetch_add(1, Relaxed) + 1;
        let slot = slot.map(str::to_owned);
        let message = ClientMessage { id, slot, request };
        let frame = Frame::within(MAX_REQUEST_BYTES, &message).map_err(|_| RequestError::RequestTooLarge)?;
        let (sender, messages) = async_channel::unbounded();
        let mut state = self.state();
        if let Some(end) = state.end {
            return Err(end.into());
        }
        let replaced = message.slot.as_deref().and_then(|slot| state.take_unsent(slot));
        if state.unsent.len() >= MOST_UNSENT {
            return Err(ClientError::TooManyUnsent);
        }
        let slot = message.slot;
        state.unsent.push_back(Unsent { id, slot, frame });
        state.waiting.insert(id, sender);
        drop(state);
        self.can_go_on.notify_one();
        if let Some((id, sender)) = replaced {
            let (id, error) = (Some(id), RequestError::Superseded);
            let _ = sender.try_send(Ok(ServiceMessage::Error { id, error }));
        }
        Ok(messages)
    }

    fn send_unsent(&self) {
        while let Some(Unsent { id, frame, .. }) = self.next_unsent() {
            if frame.write(&mut &self.stream).is_err() {
                return self.stop_sending(id);
            }
        }
    }

    /// Waits for something to send, or returns `None` once the connection has ended.
    fn next_unsent(&self) -> Option<Unsent> {
        let is_idle = |state: &mut State| state.end.is_none() && state.unsent.is_empty();
        let state = self.can_go_on.wait_while(self.state(), is_idle);
        let mut state = state.unwrap_or_else(PoisonError::into_inner);
        if state.end.is_some() {
            return None;
        }
        state.unsent.pop_front()
    }

    /// What was sent before can still be answered, or the service may have said why it ends the connection.
    fn stop_sending(&self, failed: u64) {
        let end = End::Disconnected;
        let mut state = self.state();
        state.end.get_or_insert(end);
        let unsent = mem::take(&mut state.unsent).into_iter().map(|unsent| unsent.id);
        let ended: Vec<_> = iter::once(failed)
            .chain(unsent)
            .filter_map(|id| state.waiting.remove(&id))
            .collect();
        drop(state);
        for sender in ended {
            let _ = sender.try_send(Err(end));
        }
    }

    fn receive(&self) {
        let end = self.receive_until_the_end();
        let State { waiting, .. } = mem::replace(
            &mut *self.state(),
            State {
                end: Some(end),
                ..State::default()
            },
        );
        self.can_go_on.notify_one();
        self.stream.close();
        for sender in waiting.into_values() {
            let _ = sender.try_send(Err(end));
        }
    }

    fn receive_until_the_end(&self) -> End {
        loop {
            let message = match frame::read::<ServiceMessage>(&mut &self.stream) {
                Ok(Some(message)) => message,
                Ok(None) | Err(FrameError::Truncated | FrameError::Io(_)) => return End::Disconnected,
                Err(FrameError::TooLarge | FrameError::Malformed) => return End::InvalidAnswer,
            };
            let (id, is_last) = match &message {
                ServiceMessage::Answer { id, answer, .. } => (*id, *answer != Answer::Subscribed),
                ServiceMessage::Changed { id, .. } | ServiceMessage::Live { id, .. } => (*id, false),
                ServiceMessage::Error { id: Some(id), .. } | ServiceMessage::Stopping { id } => (*id, true),
                ServiceMessage::Error { id: None, error } => return End::SentAway(*error),
            };
            let sender = if is_last {
                self.state().waiting.remove(&id)
            } else {
                self.state().waiting.get(&id).cloned()
            };
            let is_unwanted = sender.is_some_and(|sender| sender.try_send(Ok(message)).is_err());
            if is_unwanted {
                self.state().waiting.remove(&id);
            }
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn take_unsent(&mut self, slot: &str) -> Option<(u64, Sender<Received>)> {
        let is_replaced = |unsent: &Unsent| unsent.slot.as_deref() == Some(slot);
        let index = self.unsent.iter().position(is_replaced)?;
        let Unsent { id, .. } = self.unsent.remove(index)?;
        Some((id, self.waiting.remove(&id)?))
    }
}

/// An answer that is still to come. Dropping it doesn't end the request.
#[must_use = "a request can be refused, which only its answer tells"]
pub struct Pending<T> {
    messages: Receiver<Received>,
    answer: PhantomData<fn() -> T>,
}

impl<T: FromAnswer> Pending<T> {
    /// Blocks the thread until the answer is there.
    pub fn wait(self) -> Result<Fresh<T>, ClientError> {
        Self::read(self.messages.recv_blocking())
    }

    /// Like [`wait`](Self::wait), but for any executor. A waker must not itself poll or drop the future that it wakes, which
    /// would block for ever.
    pub async fn wait_async(self) -> Result<Fresh<T>, ClientError> {
        Self::read(self.messages.recv().await)
    }

    fn read(received: Result<Received, RecvError>) -> Result<Fresh<T>, ClientError> {
        match received.map_err(|_| ClientError::Disconnected)?? {
            ServiceMessage::Answer { freshness, answer, .. } => {
                let value = T::from_answer(answer).ok_or(ClientError::InvalidAnswer)?;
                Ok(Fresh { freshness, value })
            }
            ServiceMessage::Error { error, .. } => Err(error.into()),
            ServiceMessage::Changed { .. } | ServiceMessage::Live { .. } | ServiceMessage::Stopping { .. } => {
                Err(ClientError::InvalidAnswer)
            }
        }
    }
}

impl<T> fmt::Debug for Pending<T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Pending").finish_non_exhaustive()
    }
}

/// What one kind of request is answered with.
pub trait FromAnswer: Sized {
    fn from_answer(answer: Answer) -> Option<Self>;
}

impl FromAnswer for Answer {
    fn from_answer(answer: Answer) -> Option<Self> {
        Some(answer)
    }
}

impl FromAnswer for ServiceStatus {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Status(status) => Some(*status),
            _ => None,
        }
    }
}

impl FromAnswer for Overview {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Overview(overview) => Some(*overview),
            _ => None,
        }
    }
}

impl FromAnswer for Report {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Report(report) => Some(report),
            _ => None,
        }
    }
}

impl FromAnswer for SessionPage {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Sessions(page) => Some(page),
            _ => None,
        }
    }
}

impl FromAnswer for SessionDetail {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Session(session) => Some(*session),
            _ => None,
        }
    }
}

/// Shared, so that a large one isn't copied to be kept.
impl FromAnswer for Arc<SessionDetail> {
    fn from_answer(answer: Answer) -> Option<Self> {
        SessionDetail::from_answer(answer).map(Arc::new)
    }
}

impl FromAnswer for ToolDetail {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Tool(tool) => Some(*tool),
            _ => None,
        }
    }
}

impl FromAnswer for Efficiency {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Efficiency(efficiency) => Some(efficiency),
            _ => None,
        }
    }
}

impl FromAnswer for Vec<ListedPrice> {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Prices(prices) => Some(prices),
            _ => None,
        }
    }
}

impl FromAnswer for Vec<Project> {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Projects(projects) => Some(projects),
            _ => None,
        }
    }
}

impl FromAnswer for Vec<FoundSession> {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::FoundSessions(sessions) => Some(sessions),
            _ => None,
        }
    }
}

impl FromAnswer for FilterOptions {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::FilterOptions(options) => Some(options),
            _ => None,
        }
    }
}

/// Something that has begun in the background.
impl FromAnswer for () {
    fn from_answer(answer: Answer) -> Option<Self> {
        matches!(answer, Answer::Reindexing | Answer::UpdatingPrices).then_some(())
    }
}

/// What [`Request::SubscribeToChanges`] tells of, at most twice a second. Changes that come sooner share one notice.
#[derive(Debug)]
pub struct Changes {
    messages: Receiver<Received>,
}

impl Changes {
    /// Blocks the thread until the next notice. The first one comes at once, and says how fresh the data was at the start
    /// of the subscription.
    pub fn next(&self) -> Result<Freshness, ClientError> {
        Self::read(self.messages.recv_blocking())
    }

    /// Like [`next`](Self::next), but for any executor. Nothing is lost if it is dropped before it ends. A waker must
    /// not itself poll or drop the future that it wakes, which would block for ever.
    pub async fn next_async(&self) -> Result<Freshness, ClientError> {
        Self::read(self.messages.recv().await)
    }

    fn read(received: Result<Received, RecvError>) -> Result<Freshness, ClientError> {
        match received.map_err(|_| ClientError::Disconnected)?? {
            ServiceMessage::Answer {
                freshness,
                answer: Answer::Subscribed,
                ..
            }
            | ServiceMessage::Changed { freshness, .. } => Ok(freshness),
            ServiceMessage::Error { error, .. } => Err(error.into()),
            ServiceMessage::Answer { .. } | ServiceMessage::Live { .. } | ServiceMessage::Stopping { .. } => {
                Err(ClientError::InvalidAnswer)
            }
        }
    }
}

/// What [`Request::SubscribeToLive`] tells of, at most four times a second. [`LivePicture`](lustrum_model::LivePicture)
/// puts it together. Dropping it ends the subscription, so that the service needn't read the sessions any more.
#[derive(Debug)]
pub struct Live {
    messages: Receiver<Received>,
    /// Its own, so that it can't end a later subscription.
    slot: String,
    /// The service only notices that a client has gone once nothing holds on to its connection.
    connection: Weak<Connection>,
}

impl Drop for Live {
    fn drop(&mut self) {
        // Whatever is asked in the slot ends the subscription. The status is the least work.
        if let Some(connection) = self.connection.upgrade() {
            let _ = connection.ask(Request::Status, Some(&self.slot));
        }
    }
}

impl Live {
    /// Blocks the thread until the next update. The first one has every session that is running.
    pub fn next(&self) -> Result<LiveUpdate, ClientError> {
        Self::read(self.messages.recv_blocking())
    }

    /// Like [`next`](Self::next), but for any executor. Nothing is lost if it is dropped before it ends. A waker must
    /// not itself poll or drop the future that it wakes, which would block for ever.
    pub async fn next_async(&self) -> Result<LiveUpdate, ClientError> {
        Self::read(self.messages.recv().await)
    }

    fn read(received: Result<Received, RecvError>) -> Result<LiveUpdate, ClientError> {
        match received.map_err(|_| ClientError::Disconnected)?? {
            ServiceMessage::Live { update, .. } => Ok(update),
            ServiceMessage::Error { error, .. } => Err(error.into()),
            ServiceMessage::Answer { .. } | ServiceMessage::Changed { .. } | ServiceMessage::Stopping { .. } => {
                Err(ClientError::InvalidAnswer)
            }
        }
    }
}

/// Asks the service to stop, whatever its version, and waits until it has released its locks.
pub fn stop_service(state_folder: &Path) -> Result<(), ClientError> {
    stop_service_within(STOP_LIMIT, state_folder)
}

fn stop_service_within(limit: Duration, state_folder: &Path) -> Result<(), ClientError> {
    Greeted::greet(HELLO_LIMIT, Stream::connect(state_folder)?)?.stop_within(limit)
}

fn stop(mut stream: &Stream) -> Result<(), ClientError> {
    let stop = ClientMessage {
        id: 1,
        slot: None,
        request: Request::Stop,
    };
    Frame::new(&stop)?
        .write(&mut stream)
        .map_err(|_| ClientError::Disconnected)?;
    // Another version may say things that this one doesn't know.
    let mut is_stopping = false;
    while let Ok(Some(message)) = frame::read_body(&mut stream, MAX_FRAME_BYTES) {
        is_stopping |= matches!(frame::parse(&message), Ok(ServiceMessage::Stopping { id: 1 }));
    }
    if is_stopping {
        Ok(())
    } else {
        Err(ClientError::Disconnected)
    }
}

/// Closes the stream if the conversation on it takes longer.
fn within<T>(
    limit: Duration,
    stream: &Stream,
    conversation: impl FnOnce() -> Result<T, ClientError>,
) -> Result<T, ClientError> {
    let result = thread::scope(|scope| {
        let (end, has_ended) = mpsc::channel::<()>();
        thread::Builder::new()
            .name("time limit".to_owned())
            .spawn_scoped(scope, move || {
                if has_ended.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                    stream.close();
                }
            })
            .map_err(ConnectError::from)?;
        let result = conversation();
        drop(end);
        result
    });
    if stream.is_closed() {
        Err(ClientError::TimedOut)
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use std::{
        pin::pin,
        task::{Context, Wake, Waker},
        time::Instant,
    };

    use futures_lite::future::{block_on, poll_once, zip};
    use lustrum_model::{DateRange, Dimension, Filter};
    use tempfile::TempDir;

    use super::*;
    use crate::{PROTOCOL_VERSION, connection::Listener};

    const PATIENCE: Duration = Duration::from_secs(60);
    /// What the service leaves unanswered before it stops reading.
    const MOST_UNANSWERED: usize = 16;
    /// Together, these are more than any pipe or socket holds by itself.
    const LARGE_REQUESTS: usize = 40;

    /// A service that says hello as this version, and then does what the test wants.
    fn service<T: Send + 'static>(
        protocol_version: u32,
        converse: impl FnOnce(Stream) -> T + Send + 'static,
    ) -> (TempDir, thread::JoinHandle<T>) {
        let folder = tempfile::tempdir().unwrap();
        let listener = Listener::open(folder.path()).unwrap();
        let conversation = thread::spawn(move || {
            let stream = listener.accept().unwrap();
            assert_eq!(receive(&stream), serde_json::to_value(Hello::own()).unwrap());
            let hello = Hello {
                protocol_version,
                program_version: "0.0.9".to_owned(),
            };
            send(&stream, &hello);
            converse(stream)
        });
        (folder, conversation)
    }

    fn send(mut stream: &Stream, message: &impl serde::Serialize) {
        Frame::new(message).unwrap().write(&mut stream).unwrap();
    }

    fn receive(mut stream: &Stream) -> serde_json::Value {
        frame::read(&mut stream).unwrap().unwrap()
    }

    fn report_request() -> ReportRequest {
        ReportRequest {
            filter: Filter::new("UTC", DateRange::default()),
            by: Dimension::Tool,
        }
    }

    fn large_request() -> ReportRequest {
        ReportRequest {
            filter: Filter::new("x".repeat(200 * 1024), DateRange::default()),
            by: Dimension::Tool,
        }
    }

    fn reindex_request() -> ReindexRequest {
        ReindexRequest {
            source: None,
            dates: DateRange::default(),
            time_zone: "UTC".to_owned(),
        }
    }

    fn fresh(changed_at: u64) -> Freshness {
        Freshness {
            changed_at: Some(changed_at as i64),
            is_importing: false,
        }
    }

    /// Tells by its freshness which request it answers.
    fn answer(id: u64) -> ServiceMessage {
        ServiceMessage::Answer {
            id,
            freshness: fresh(id),
            answer: Answer::UpdatingPrices,
        }
    }

    fn id_in(answer: Result<Fresh<()>, ClientError>) -> i64 {
        answer.unwrap().freshness.changed_at.unwrap()
    }

    fn next_id(mut stream: &Stream) -> u64 {
        frame::read::<ClientMessage>(&mut stream).unwrap().unwrap().id
    }

    fn is_superseded<T>(answer: Result<T, ClientError>) -> bool {
        matches!(answer, Err(ClientError::Refused(RequestError::Superseded)))
    }

    #[track_caller]
    fn promptly<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (sender, result) = mpsc::channel();
        thread::spawn(move || sender.send(work()));
        result.recv_timeout(PATIENCE).unwrap()
    }

    /// A client whose service reads nothing until it is told how many requests to read. It returns their IDs.
    struct Stuck {
        client: Client,
        large: Vec<Pending<Report>>,
        read: mpsc::Sender<usize>,
        conversation: thread::JoinHandle<Vec<u64>>,
        _folder: TempDir,
    }

    impl Stuck {
        fn new() -> Self {
            let (read, told) = mpsc::channel();
            let (folder, conversation) = service(PROTOCOL_VERSION, move |stream| {
                let count = told.recv().unwrap_or_default();
                (0..count).map(|_| next_id(&stream)).collect()
            });
            let client = Client::connect(folder.path()).unwrap();
            let (client, large) = promptly(move || {
                let large = (0..LARGE_REQUESTS).map(|_| client.report(large_request(), None).unwrap());
                let large = large.collect();
                (client, large)
            });
            Self {
                client,
                large,
                read,
                conversation,
                _folder: folder,
            }
        }
    }

    #[test]
    fn a_service_of_another_version_is_recognised() {
        for version in [PROTOCOL_VERSION - 1, PROTOCOL_VERSION + 1] {
            let (folder, conversation) = service(version, drop);

            let error = Client::connect(folder.path()).unwrap_err();

            assert!(!error.is_retryable());
            assert!(matches!(error, ClientError::OtherVersion(service)
                if service.protocol_version == version && service.program_version == "0.0.9"));
            conversation.join().unwrap();
        }
    }

    #[test]
    fn a_service_of_any_version_can_be_stopped() {
        for version in [PROTOCOL_VERSION - 1, PROTOCOL_VERSION, PROTOCOL_VERSION + 1] {
            let (folder, conversation) = service(version, |stream| {
                let request = receive(&stream);
                send(&stream, &serde_json::json!({"stopping": {"id": 1}}));
                send(&stream, &"something that this version doesn't know");
                request
            });

            stop_service(folder.path()).unwrap();

            assert_eq!(
                conversation.join().unwrap(),
                serde_json::json!({"id": 1, "request": "admin.stop"})
            );
        }
    }

    #[test]
    fn a_service_that_never_said_that_it_stops_has_not_been_stopped() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            receive(&stream);
            send(&stream, &serde_json::json!({"stopping": {"id": 2}}));
        });

        let error = stop_service(folder.path()).unwrap_err();

        assert!(matches!(error, ClientError::Disconnected));
        assert!(error.is_retryable());
        conversation.join().unwrap();
    }

    #[test]
    fn a_service_that_hangs_does_not_hang_its_clients() {
        let soon = Duration::from_millis(50);
        let folder = tempfile::tempdir().unwrap();
        let _hanging = Listener::open(folder.path()).unwrap();
        let error = Client::connect_within(soon, folder.path()).unwrap_err();
        assert!(matches!(error, ClientError::TimedOut));
        assert!(error.is_retryable());

        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            receive(&stream);
            send(&stream, &serde_json::json!({"stopping": {"id": 1}}));
            assert!(frame::read::<ClientMessage>(&mut &stream).unwrap().is_none());
        });
        let error = stop_service_within(soon, folder.path()).unwrap_err();
        assert!(matches!(error, ClientError::TimedOut));
        conversation.join().unwrap();
    }

    #[test]
    fn a_message_that_makes_no_sense_ends_every_wait_and_is_not_worth_a_retry() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            receive(&stream);
            receive(&stream);
            send(&stream, &serde_json::json!({"news": {"id": 1}}));
            stream
        });
        let client = Client::connect(folder.path()).unwrap();
        let pending = [(); 2].map(|()| client.report(report_request(), None).unwrap());

        for pending in pending {
            let error = pending.wait().unwrap_err();
            assert!(matches!(error, ClientError::InvalidAnswer));
            assert!(!error.is_retryable());
        }
        let later = client.report(report_request(), None);
        assert!(matches!(later, Err(ClientError::InvalidAnswer)));
        conversation.join().unwrap();
    }

    #[test]
    fn a_client_that_is_sent_away_learns_why() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            receive(&stream);
            send(
                &stream,
                &serde_json::json!({"error": {"id": null, "error": "not_understood"}}),
            );
        });
        let client = Client::connect(folder.path()).unwrap();

        let answer = client.report(report_request(), None).unwrap().wait();

        assert!(matches!(answer, Err(ClientError::Refused(RequestError::NotUnderstood))));
        conversation.join().unwrap();
    }

    #[test]
    fn a_request_is_forgotten_once_it_is_answered_or_nobody_waits_for_it() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            let subscribed = ServiceMessage::Answer {
                id: 1,
                freshness: fresh(1),
                answer: Answer::Subscribed,
            };
            receive(&stream);
            send(&stream, &subscribed);
            receive(&stream);
            let freshness = fresh(2);
            send(&stream, &ServiceMessage::Changed { id: 1, freshness });
            send(&stream, &answer(2));
            stream
        });
        let client = Client::connect(folder.path()).unwrap();
        let changes = client.subscribe_to_changes().unwrap();
        assert_eq!(changes.next().unwrap(), fresh(1));
        drop(changes);

        client.reindex(reindex_request()).unwrap().wait().unwrap();

        assert!(client.connection.state().waiting.is_empty());
        conversation.join().unwrap();
    }

    #[test]
    fn a_service_that_does_not_run_cannot_be_stopped() {
        let folder = tempfile::tempdir().unwrap();

        let error = stop_service(folder.path()).unwrap_err();

        assert!(matches!(error, ClientError::Connect(ConnectError::NotRunning)));
        assert!(error.is_retryable());
    }

    #[test]
    fn a_connection_that_is_lost_ends_every_wait() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            receive(&stream);
            receive(&stream);
        });
        let client = Client::connect(folder.path()).unwrap();
        let pending = [(); 2].map(|()| client.report(report_request(), None).unwrap());

        conversation.join().unwrap();

        for pending in pending {
            assert!(matches!(pending.wait(), Err(ClientError::Disconnected)));
        }
        let later = client.report(report_request(), None);
        assert!(matches!(later, Err(ClientError::Disconnected)));
    }

    #[test]
    fn the_service_notices_when_a_client_is_dropped() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            frame::read::<ClientMessage>(&mut &stream).unwrap().is_none()
        });

        drop(Client::connect(folder.path()).unwrap());

        assert!(conversation.join().unwrap());
    }

    #[test]
    fn asking_does_not_wait_for_a_service_that_reads_nothing() {
        let stuck = Stuck::new();
        let client = stuck.client;

        let client = promptly(move || {
            drop(client.status().unwrap());
            drop(client.report(large_request(), Some("page")).unwrap());
            drop(client.reindex(reindex_request()).unwrap());
            drop(client.update_prices().unwrap());
            drop(client.subscribe_to_changes().unwrap());
            drop(client.subscribe_to_live().unwrap());
            client
        });

        assert!(!client.connection.state().unsent.is_empty());
    }

    #[test]
    fn asking_does_not_wait_while_the_service_has_enough_to_answer() {
        let (all_asked, may_answer) = mpsc::channel();
        let (folder, conversation) = service(PROTOCOL_VERSION, move |stream| {
            let first: Vec<_> = (0..MOST_UNANSWERED).map(|_| next_id(&stream)).collect();
            may_answer.recv().unwrap();
            for id in first {
                send(&stream, &answer(id));
                send(&stream, &answer(next_id(&stream)));
            }
            stream
        });
        let client = Client::connect(folder.path()).unwrap();

        let (_client, pending) = promptly(move || {
            let pending: Vec<_> = (0..2 * MOST_UNANSWERED)
                .map(|_| client.update_prices().unwrap())
                .collect();
            (client, pending)
        });
        all_asked.send(()).unwrap();

        for (index, pending) in pending.into_iter().enumerate() {
            assert_eq!(id_in(pending.wait()), index as i64 + 1);
        }
        conversation.join().unwrap();
    }

    #[test]
    fn a_request_that_is_replaced_before_it_was_sent_never_arrives() {
        let stuck = Stuck::new();
        let client = &stuck.client;
        let ask = |slot| client.report(report_request(), slot).unwrap();
        let first_of_page = ask(Some("page"));
        let _sidebar = ask(Some("sidebar"));
        let _without_slot = [ask(None), ask(None)];
        let second_of_page = ask(Some("page"));
        let _last_of_page = ask(Some("page"));

        assert!(is_superseded(first_of_page.wait()));
        assert!(is_superseded(block_on(second_of_page.wait_async())));

        stuck.read.send(LARGE_REQUESTS + 4).unwrap();
        let large = LARGE_REQUESTS as u64;
        let arrived = stuck.conversation.join().unwrap();
        assert_eq!(arrived[..LARGE_REQUESTS], (1..=large).collect::<Vec<_>>());
        assert_eq!(arrived[LARGE_REQUESTS..], [2, 3, 4, 6].map(|index| large + index));
    }

    #[test]
    fn a_request_that_was_sent_is_left_to_the_service_to_replace() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            let ids = [(); 2].map(|()| next_id(&stream));
            send(&stream, &answer(ids[0]));
            send(&stream, &answer(ids[1]));
            stream
        });
        let client = Client::connect(folder.path()).unwrap();
        let ask = || client.ask_for::<()>(Request::UpdatePrices, Some("page")).unwrap();
        let first = ask();
        let started = Instant::now();
        while !client.connection.state().unsent.is_empty() {
            assert!(started.elapsed() < PATIENCE);
            thread::yield_now();
        }

        let second = ask();

        assert_eq!([first, second].map(|pending| id_in(pending.wait())), [1, 2]);
        conversation.join().unwrap();
    }

    #[test]
    fn only_so_many_requests_wait_to_be_sent() {
        let stuck = Stuck::new();
        let client = &stuck.client;
        let replaced = client.report(report_request(), Some("page")).unwrap();

        let refused = (0..=MOST_UNSENT).find_map(|_| client.status().err()).unwrap();

        assert!(matches!(refused, ClientError::TooManyUnsent));
        assert!(refused.is_retryable());
        assert_eq!(client.connection.state().unsent.len(), MOST_UNSENT);
        assert!(client.report(report_request(), Some("sidebar")).is_err());
        assert!(client.report(report_request(), Some("page")).is_ok());
        assert!(is_superseded(replaced.wait()));
    }

    #[test]
    fn answers_in_another_order_reach_those_who_asked() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            let ids = [(); 6].map(|()| next_id(&stream));
            for id in ids.into_iter().rev() {
                send(&stream, &answer(id));
            }
            stream
        });
        let client = Client::connect(folder.path()).unwrap();
        let [first, second, third, fourth, fifth, sixth] = [(); 6].map(|()| client.update_prices().unwrap());

        let blocking = thread::spawn(move || [first, second].map(|pending| id_in(pending.wait())));
        let awaited = block_on(zip(
            zip(third.wait_async(), fourth.wait_async()),
            zip(fifth.wait_async(), sixth.wait_async()),
        ));

        let ((third, fourth), (fifth, sixth)) = awaited;
        assert_eq!([third, fourth, fifth, sixth].map(id_in), [3, 4, 5, 6]);
        assert_eq!(blocking.join().unwrap(), [1, 2]);
        conversation.join().unwrap();
    }

    #[test]
    fn a_wait_that_is_given_up_does_not_disturb_the_others() {
        let (given_up, may_answer) = mpsc::channel();
        let (folder, conversation) = service(PROTOCOL_VERSION, move |stream| {
            let ids = [(); 3].map(|()| next_id(&stream));
            may_answer.recv().unwrap();
            for id in ids {
                send(&stream, &answer(id));
            }
            stream
        });
        let client = Client::connect(folder.path()).unwrap();
        let [first, second, third] = [(); 3].map(|()| client.update_prices().unwrap());

        {
            let waiting = pin!(second.wait_async());
            assert!(block_on(poll_once(waiting)).is_none());
        }
        given_up.send(()).unwrap();

        let (first, third) = block_on(zip(first.wait_async(), third.wait_async()));
        assert_eq!([first, third].map(id_in), [1, 3]);
        assert!(client.connection.state().waiting.is_empty());
        conversation.join().unwrap();
    }

    #[test]
    fn one_thread_can_follow_everything_at_once() {
        let (folder, conversation) = service(PROTOCOL_VERSION, |stream| {
            let [changes, live] = [(); 2].map(|()| next_id(&stream));
            let update = LiveUpdate::default();
            send(&stream, &ServiceMessage::Live { id: live, update });
            let subscribed = ServiceMessage::Answer {
                id: changes,
                freshness: fresh(1),
                answer: Answer::Subscribed,
            };
            send(&stream, &subscribed);
            let freshness = fresh(2);
            send(&stream, &ServiceMessage::Changed { id: changes, freshness });
        });
        let client = Client::connect(folder.path()).unwrap();
        let (changes, live) = (
            client.subscribe_to_changes().unwrap(),
            client.subscribe_to_live().unwrap(),
        );

        let following = async move {
            let (told, update) = zip(changes.next_async(), live.next_async()).await;
            assert_eq!(told.unwrap(), fresh(1));
            assert_eq!(update.unwrap(), LiveUpdate::default());
            assert_eq!(changes.next_async().await.unwrap(), fresh(2));
            let (told, update) = zip(changes.next_async(), live.next_async()).await;
            assert!(matches!(told, Err(ClientError::Disconnected)));
            assert!(matches!(update, Err(ClientError::Disconnected)));
        };

        // An executor may move it to another thread.
        thread::spawn(|| block_on(following)).join().unwrap();
        conversation.join().unwrap();
    }

    #[test]
    fn a_live_subscription_ends_when_it_is_dropped_and_ends_no_later_one() {
        let (arrived, requests) = mpsc::channel();
        let (folder, conversation) = service(PROTOCOL_VERSION, move |stream| {
            for _ in 0..4 {
                arrived.send(receive(&stream)).unwrap();
            }
        });
        let client = Client::connect(folder.path()).unwrap();
        // One that hasn't been sent would be replaced by its end.
        let next = || requests.recv_timeout(PATIENCE).unwrap();

        let live = client.subscribe_to_live().unwrap();
        let first = next();
        let later = client.subscribe_to_live().unwrap();
        let second = next();
        drop(live);
        let end_of_first = next();
        drop(later);
        let end_of_second = next();

        conversation.join().unwrap();
        for (subscription, end) in [(&first, &end_of_first), (&second, &end_of_second)] {
            assert_eq!(subscription["request"], "live.subscribe");
            assert_eq!(end["request"], "status");
            assert_eq!(subscription["slot"], end["slot"]);
        }
        assert_ne!(first["slot"], second["slot"]);
    }

    #[test]
    fn dropping_a_client_that_is_stuck_ends_its_waits_and_threads() {
        let stuck = Stuck::new();
        let client = stuck.client;
        let connection = Arc::downgrade(&client.connection);

        promptly(move || drop(client));

        for pending in stuck.large {
            assert!(matches!(pending.wait(), Err(ClientError::Disconnected)));
        }
        let started = Instant::now();
        // Each thread holds on to the connection for as long as it runs.
        while connection.strong_count() > 0 {
            assert!(started.elapsed() < PATIENCE);
            thread::yield_now();
        }
    }

    #[test]
    fn a_service_that_goes_away_ends_what_is_still_to_be_sent() {
        let stuck = Stuck::new();
        assert!(!stuck.client.connection.state().unsent.is_empty());

        drop(stuck.read);
        stuck.conversation.join().unwrap();

        let large = stuck.large;
        let answers = promptly(move || large.into_iter().map(Pending::wait).collect::<Vec<_>>());
        for answer in answers {
            assert!(matches!(answer, Err(ClientError::Disconnected)));
        }
        let later = stuck.client.report(report_request(), None);
        assert!(matches!(later, Err(ClientError::Disconnected)));
        assert!(stuck.client.connection.state().waiting.is_empty());
    }

    #[test]
    fn whoever_is_told_of_an_answer_can_ask_again_at_once() {
        struct AskAgain {
            client: Client,
            asked: mpsc::Sender<Pending<()>>,
        }

        impl Wake for AskAgain {
            fn wake(self: Arc<Self>) {
                let _ = self.asked.send(self.client.update_prices().unwrap());
            }
        }

        let (is_waiting, may_answer) = mpsc::channel();
        let (folder, conversation) = service(PROTOCOL_VERSION, move |stream| {
            may_answer.recv().unwrap();
            for _ in 0..2 {
                send(&stream, &answer(next_id(&stream)));
            }
            stream
        });
        let client = Client::connect(folder.path()).unwrap();
        let (asked, again) = mpsc::channel();
        let pending = client.update_prices().unwrap();
        let waker = Waker::from(Arc::new(AskAgain { client, asked }));

        let mut waiting = pin!(pending.wait_async());
        assert!(waiting.as_mut().poll(&mut Context::from_waker(&waker)).is_pending());
        is_waiting.send(()).unwrap();

        let again = again.recv_timeout(PATIENCE).unwrap();
        assert_eq!(id_in(again.wait()), 2);
        assert_eq!(id_in(block_on(waiting)), 1);
        conversation.join().unwrap();
    }
}
