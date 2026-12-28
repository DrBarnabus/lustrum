use std::{
    collections::HashMap,
    fmt,
    marker::PhantomData,
    mem,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Duration,
};

use lustrum_model::{
    Efficiency, EfficiencyRequest, ListedPrice, LiveUpdate, Overview, OverviewRequest, PricesRequest, Project,
    ReindexRequest, Report, ReportRequest, ServiceStatus, SessionDetail, SessionPage, SessionRequest, SessionsRequest,
    Tools, ToolsRequest,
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
    #[error("the service sent something that isn't an answer")]
    InvalidAnswer,
}

impl ClientError {
    /// Whether the same may succeed on a new connection.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Refused(error) => error.is_retryable(),
            Self::Connect(ConnectError::NotRunning | ConnectError::Busy) | Self::Disconnected | Self::TimedOut => true,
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

/// Why nothing more can be received.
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
#[derive(Debug)]
pub struct Client {
    service: Hello,
    connection: Arc<Connection>,
}

#[derive(Debug)]
struct Connection {
    stream: Stream,
    /// Held while something is sent, so that messages don't mix.
    last_id: Mutex<u64>,
    waiting: Mutex<Result<HashMap<u64, Sender<Received>>, End>>,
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
            last_id: Mutex::new(0),
            waiting: Mutex::new(Ok(HashMap::new())),
        });
        let receiving = Arc::clone(&connection);
        thread::Builder::new()
            .name("service".to_owned())
            .spawn(move || receiving.receive())
            .map_err(ConnectError::from)?;
        Ok(Client { service, connection })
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

    pub fn service(&self) -> &Hello {
        &self.service
    }

    pub fn status(&self) -> Result<Pending<ServiceStatus>, ClientError> {
        self.ask(Request::Status, None)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn overview(&self, request: OverviewRequest, slot: Option<&str>) -> Result<Pending<Overview>, ClientError> {
        self.ask(Request::Overview(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn report(&self, request: ReportRequest, slot: Option<&str>) -> Result<Pending<Report>, ClientError> {
        self.ask(Request::Report(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn sessions(&self, request: SessionsRequest, slot: Option<&str>) -> Result<Pending<SessionPage>, ClientError> {
        self.ask(Request::Sessions(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn session(&self, request: SessionRequest, slot: Option<&str>) -> Result<Pending<SessionDetail>, ClientError> {
        self.ask(Request::Session(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn tools(&self, request: ToolsRequest, slot: Option<&str>) -> Result<Pending<Tools>, ClientError> {
        self.ask(Request::Tools(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn efficiency(
        &self,
        request: EfficiencyRequest,
        slot: Option<&str>,
    ) -> Result<Pending<Efficiency>, ClientError> {
        self.ask(Request::Efficiency(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    ///
    /// Until this start's prices are stored, it is refused with [`RequestError::Preparing`]. Ask again after a moment,
    /// because no change need be told of when that ends.
    pub fn prices(&self, request: PricesRequest, slot: Option<&str>) -> Result<Pending<Vec<ListedPrice>>, ClientError> {
        self.ask(Request::Prices(request), slot)
    }

    /// If something else is still being asked in the same slot, that ends with [`RequestError::Superseded`].
    pub fn projects(&self, slot: Option<&str>) -> Result<Pending<Vec<Project>>, ClientError> {
        self.ask(Request::Projects, slot)
    }

    /// Everything that is stored from now on is told of. A second subscription of the same client ends the first.
    pub fn subscribe_to_changes(&self) -> Result<Changes, ClientError> {
        let subscribed: Pending<Subscribed> = self.ask(Request::SubscribeToChanges, None)?;
        let (freshness, messages) = (subscribed.receive()?.freshness, subscribed.messages);
        Ok(Changes { freshness, messages })
    }

    /// A second subscription of the same client ends the first.
    pub fn subscribe_to_live(&self) -> Result<Live, ClientError> {
        let messages = self.connection.send(Request::SubscribeToLive, None)?;
        Ok(Live { messages })
    }

    /// Returns once it is accepted. It is carried out in the background, and forgotten if the service stops before it has
    /// ended.
    pub fn reindex(&self, request: ReindexRequest) -> Result<(), ClientError> {
        let reindexing: Pending<Reindexing> = self.ask(Request::Reindex(request), None)?;
        reindexing.wait().map(drop)
    }

    /// Has newer prices downloaded in the background, and returns once that has begun.
    pub fn update_prices(&self) -> Result<(), ClientError> {
        let updating: Pending<UpdatingPrices> = self.ask(Request::UpdatePrices, None)?;
        updating.wait().map(drop)
    }

    fn ask<T>(&self, request: Request, slot: Option<&str>) -> Result<Pending<T>, ClientError> {
        let messages = self.connection.send(request, slot)?;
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
    fn send(&self, request: Request, slot: Option<&str>) -> Result<Receiver<Received>, ClientError> {
        let mut last_id = self.last_id.lock().unwrap_or_else(PoisonError::into_inner);
        let id = *last_id + 1;
        let message = ClientMessage {
            id,
            slot: slot.map(str::to_owned),
            request,
        };
        let frame = Frame::within(MAX_REQUEST_BYTES, &message).map_err(|_| RequestError::RequestTooLarge)?;
        *last_id = id;
        let (sender, messages) = mpsc::channel();
        let mut waiting = self.waiting();
        waiting.as_mut().map_err(|end| *end)?.insert(id, sender);
        drop(waiting);
        frame.write(&mut &self.stream).map_err(|_| ClientError::Disconnected)?;
        Ok(messages)
    }

    fn receive(&self) {
        let end = self.receive_until_the_end();
        let waiting = mem::replace(&mut *self.waiting(), Err(end));
        for sender in waiting.into_iter().flat_map(HashMap::into_values) {
            let _ = sender.send(Err(end));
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
            let mut waiting = self.waiting();
            let Ok(waiting) = waiting.as_mut() else {
                return End::Disconnected;
            };
            let is_wanted = waiting.get(&id).is_some_and(|sender| sender.send(Ok(message)).is_ok());
            if is_last || !is_wanted {
                waiting.remove(&id);
            }
        }
    }

    fn waiting(&self) -> MutexGuard<'_, Result<HashMap<u64, Sender<Received>>, End>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// An answer that is still to come. Dropping it doesn't end the request.
pub struct Pending<T> {
    messages: Receiver<Received>,
    answer: PhantomData<fn() -> T>,
}

impl<T: FromAnswer> Pending<T> {
    pub fn wait(self) -> Result<Fresh<T>, ClientError> {
        self.receive()
    }

    fn receive(&self) -> Result<Fresh<T>, ClientError> {
        match self.messages.recv().map_err(|_| ClientError::Disconnected)?? {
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

impl FromAnswer for Tools {
    fn from_answer(answer: Answer) -> Option<Self> {
        match answer {
            Answer::Tools(tools) => Some(*tools),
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

struct Subscribed;

impl FromAnswer for Subscribed {
    fn from_answer(answer: Answer) -> Option<Self> {
        (answer == Answer::Subscribed).then_some(Self)
    }
}

struct Reindexing;

impl FromAnswer for Reindexing {
    fn from_answer(answer: Answer) -> Option<Self> {
        (answer == Answer::Reindexing).then_some(Self)
    }
}

struct UpdatingPrices;

impl FromAnswer for UpdatingPrices {
    fn from_answer(answer: Answer) -> Option<Self> {
        (answer == Answer::UpdatingPrices).then_some(Self)
    }
}

/// What [`Request::SubscribeToChanges`] tells of, at most twice a second. Changes that come sooner share one notice.
#[derive(Debug)]
pub struct Changes {
    /// How fresh the data was at the start of the subscription.
    pub freshness: Freshness,
    messages: Receiver<Received>,
}

impl Changes {
    pub fn next(&self) -> Result<Freshness, ClientError> {
        match self.messages.recv().map_err(|_| ClientError::Disconnected)?? {
            ServiceMessage::Changed { freshness, .. } => Ok(freshness),
            ServiceMessage::Error { error, .. } => Err(error.into()),
            ServiceMessage::Answer { .. } | ServiceMessage::Live { .. } | ServiceMessage::Stopping { .. } => {
                Err(ClientError::InvalidAnswer)
            }
        }
    }
}

/// What [`Request::SubscribeToLive`] tells of, at most twice a second. [`LivePicture`](lustrum_model::LivePicture) puts it
/// together.
#[derive(Debug)]
pub struct Live {
    messages: Receiver<Received>,
}

impl Live {
    /// The first one has every session that is running.
    pub fn next(&self) -> Result<LiveUpdate, ClientError> {
        match self.messages.recv().map_err(|_| ClientError::Disconnected)?? {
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
    use lustrum_model::{DateRange, Dimension, Filter};
    use tempfile::TempDir;

    use super::*;
    use crate::{PROTOCOL_VERSION, connection::Listener};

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
            let freshness = Freshness {
                changed_at: None,
                is_importing: false,
            };
            let answer = |id, answer| ServiceMessage::Answer { id, freshness, answer };
            receive(&stream);
            send(&stream, &answer(1, Answer::Subscribed));
            receive(&stream);
            send(&stream, &ServiceMessage::Changed { id: 1, freshness });
            send(&stream, &answer(2, Answer::Reindexing));
            stream
        });
        let client = Client::connect(folder.path()).unwrap();
        drop(client.subscribe_to_changes().unwrap());

        let everything = ReindexRequest {
            source: None,
            dates: DateRange::default(),
            time_zone: "UTC".to_owned(),
        };
        client.reindex(everything).unwrap();

        assert!(client.connection.waiting().as_ref().unwrap().is_empty());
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
}
