use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::Instant,
};

use lustrum_collect::Online;
use lustrum_model::{
    Batch, Cost, DateRange, Dimension, Filter, FilterOptions, FindSessionsRequest, FirstOf, Following, ListedPrice,
    LiveEvent, LiveEventKind, LivePicture, LiveSession, LiveSessionUpdate, LiveUpdate, Location, LongContext, Message,
    OverviewRequest, Positions, Price, PriceOrigin, PricesRequest, Project, Report, ReportRequest, SessionDetail,
    SessionKey, SessionRequest, Source, SourceMode, SourceState, StackBy, ThreadId, ThreadKey, TokenRates, Tool,
    ToolCallDetail, ToolKind, ToolReport, ToolRow, ToolTotals,
};
use lustrum_protocol::{
    Answer, Client, ClientError, ClientMessage, Freshness, Hello, MAX_REQUEST_BYTES, PROTOCOL_VERSION, Request,
    RequestError, ServiceMessage,
    connection::ConnectError,
    frame::{self, Frame, MAX_FRAME_BYTES},
};
use lustrum_query::worker::{self, Failure, Refusal};
use lustrum_store::{LastChange, Store};
use tempfile::TempDir;

use super::{connection::*, *};
use crate::{
    DataFolder, Folders, Inbox,
    captured_log::CapturedLog,
    collecting::{SyncNews, Waiter},
    supervisor::{self, Answered, Event, Job, JobId, Outcome},
};

const PATIENCE: Duration = Duration::from_secs(60);
/// More than any pipe or socket holds by itself.
const MORE_THAN_FITS: usize = 1024 * 1024;

/// A server whose analytics are in the hands of the test.
struct Service {
    folder: TempDir,
    listening: Option<Listening>,
    lookups: Option<Lookups>,
    connections: Option<Connections>,
    changes: Arc<ChangeFeed>,
    live: Arc<LiveFeed>,
    status: Arc<StatusBoard>,
    analytics: Receiver<Event>,
    inbox: Inbox,
}

fn let_subscribers_begin_at_once(feed: &Arc<LiveFeed>) {
    let (told, subscribers) = mpsc::channel();
    feed.attach(move || told.send(()).unwrap());
    let feed = Arc::downgrade(feed);
    thread::spawn(move || {
        for () in subscribers {
            if let Some(feed) = feed.upgrade() {
                feed.let_subscribers_begin();
            }
        }
    });
}

impl Service {
    fn start() -> Self {
        Self::start_in(tempfile::tempdir().unwrap())
    }

    fn start_in(folder: TempDir) -> Self {
        let (events, analytics) = mpsc::channel();
        let inbox = Inbox::default();
        let changes = Arc::<ChangeFeed>::default();
        let live = Arc::<LiveFeed>::default();
        let_subscribers_begin_at_once(&live);
        let folders = Folders {
            config: "/config".into(),
            data: DataFolder::new("/data"),
            default_source: "/claude".into(),
        };
        let status = Arc::new(StatusBoard::new(folder.path(), &folders, 1));
        status.list(&[Source {
            name: "home".to_owned(),
            path: "/home/sam/.claude".to_owned(),
            agent_type: "claude-code".to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        }]);
        status.note_online("home", online(true), 1);
        status.note_prices_stored();
        changes.tell(None, &status);
        drop(open_store(&folder));
        let lookups = Lookups::open(database_in(&folder)).unwrap();
        let services = Services {
            analytics: Asker {
                events,
                answer_limit: PATIENCE,
            },
            changes: Arc::clone(&changes),
            live: Arc::clone(&live),
            status: Arc::clone(&status),
            rereader: inbox.rereader(),
            price_checker: inbox.price_checker(),
            desk: lookups.desk(inbox.syncer(), Arc::clone(&changes)),
            stopper: inbox.stopper(),
        };
        let connections = Connections::default();
        Self {
            listening: Some(Listening::start(folder.path(), &connections, services).unwrap()),
            connections: Some(connections),
            lookups: Some(lookups),
            folder,
            changes,
            live,
            status,
            analytics,
            inbox,
        }
    }

    fn client(&self) -> Client {
        Client::connect(self.folder.path()).unwrap()
    }

    fn raw_client(&self) -> RawClient {
        let stream = self.silent_client();
        assert_eq!(Hello::exchange(&stream).unwrap(), Hello::own());
        RawClient(stream)
    }

    /// Doesn't even say hello.
    fn silent_client(&self) -> Stream {
        Stream::connect(self.folder.path()).unwrap()
    }

    #[track_caller]
    fn next_job(&self) -> Job {
        match self.analytics.recv_timeout(PATIENCE).unwrap() {
            Event::Asked(job) => job,
            other => panic!("{other:?}"),
        }
    }

    #[track_caller]
    fn next_cancelled(&self) -> JobId {
        match self.analytics.recv_timeout(PATIENCE).unwrap() {
            Event::Cancelled(job) => job,
            other => panic!("{other:?}"),
        }
    }

    /// Stores a message of the session, as if the source had just been read.
    fn store_message(&self, source: &str, session: &str) {
        let mut store = open_store(&self.folder);
        store
            .register_source(&Source {
                name: source.to_owned(),
                path: format!("/home/sam/{source}"),
                agent_type: "agent-a".to_owned(),
                mode: SourceMode::Auto,
                state: SourceState::Online,
            })
            .unwrap();
        store.apply(&batch(source, session)).unwrap();
    }

    #[track_caller]
    fn next_sync(&self, session: &str) -> Waiter {
        let (asked, waiter) = self.inbox.next_sync_within(PATIENCE).unwrap();
        assert_eq!(asked, session);
        waiter
    }

    /// Runs `test` while the filter options are being read, which lasts until it drops what it is given.
    fn while_the_filter_options_are_read(&self, test: impl FnOnce(mpsc::Sender<()>)) {
        let lookups = self.lookups.as_ref().unwrap();
        let desk = lookups.desk(self.inbox.syncer(), Arc::clone(&self.changes));
        let (reading, is_reading) = mpsc::channel();
        let (in_use, is_free) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(move || {
                let is_wanted = || {
                    reading.send(()).unwrap();
                    // Not timed out, or what `test` asked for could have waited for this.
                    assert_eq!(is_free.recv_timeout(PATIENCE), Err(RecvTimeoutError::Disconnected));
                    false
                };
                let _ = desk.filter_options(is_wanted);
            });
            is_reading.recv_timeout(PATIENCE).unwrap();
            test(in_use);
        });
    }

    /// Whatever else reads the database, apart from the filter options, waits until `test` drops what it is given.
    fn while_the_database_is_in_use(&self, test: impl FnOnce(mpsc::Sender<()>)) {
        let lookups = self.lookups.as_ref().unwrap();
        let desk = lookups.desk(self.inbox.syncer(), Arc::clone(&self.changes));
        let (reading, is_reading) = mpsc::channel();
        let (in_use, is_free) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(move || {
                let is_wanted = || {
                    reading.send(()).unwrap();
                    let _ = is_free.recv_timeout(PATIENCE);
                    false
                };
                let _ = desk.session(&session_request("session-1", false), None, is_wanted);
            });
            is_reading.recv_timeout(PATIENCE).unwrap();
            test(in_use);
        });
    }

    fn change(&self, number: i64) {
        let stored_at = 1_000 + number;
        self.changes.tell(Some(LastChange { number, stored_at }), &self.status);
    }

    fn importing(&self, is_importing: bool) {
        self.status.note_online("home", online(!is_importing), 1);
        self.changes.tell(None, &self.status);
    }
}

fn database_in(folder: &TempDir) -> std::path::PathBuf {
    folder.path().join("lustrum.db")
}

fn open_store(folder: &TempDir) -> Store {
    Store::open(database_in(folder)).unwrap()
}

fn batch(source: &str, session: &str) -> Batch {
    Batch {
        source: source.to_owned(),
        item: session.to_owned(),
        parser_version: 1,
        sessions: vec![lustrum_model::Session {
            id: session.to_owned(),
            holds_main_thread: true,
            last_position: 0,
            first_event_at: Some(1),
            last_event_at: Some(1),
            project: None,
            guessed_project: None,
            start_directory: None,
            entrypoint: None,
            title: None,
            client_version: None,
        }],
        messages: vec![Message {
            id: format!("{source}-{session}"),
            thread: ThreadKey {
                session: session.to_owned(),
                thread: ThreadId::Main,
            },
            positions: Positions { first: 0, last: 0 },
            occurred_at: 1,
            ended_at: 1,
            turn: None,
            location: None,
            stop_reason: None,
            skill: None,
            effort: None,
            context_tokens: Some(5),
            model_calls: Vec::new(),
            tool_calls: Vec::new(),
        }],
        ..Batch::default()
    }
}

/// Sends and receives message by message, so that a test can do what no client should.
struct RawClient(Stream);

impl RawClient {
    fn ask(&self, id: u64, slot: Option<&str>, request: Request) {
        let slot = slot.map(str::to_owned);
        self.send(&Frame::new(&ClientMessage { id, slot, request }).unwrap());
    }

    fn send(&self, frame: &Frame) {
        frame.write(&mut &self.0).unwrap();
    }

    fn send_bytes(&self, bytes: &[u8]) {
        (&self.0).write_all(bytes).unwrap();
    }

    /// `None` once the connection has closed.
    fn next(&self) -> Option<ServiceMessage> {
        frame::read(&mut &self.0).unwrap()
    }

    #[track_caller]
    fn next_session(&self) -> (u64, SessionDetail) {
        match self.next().unwrap() {
            ServiceMessage::Answer {
                id,
                answer: Answer::Session(session),
                ..
            } => (id, *session),
            other => panic!("{other:?}"),
        }
    }
}

fn online(is_complete: bool) -> Online {
    Online {
        following: Following::Watching,
        failures: Vec::new(),
        unread_files: Vec::new(),
        has_sessions_folder: true,
        is_complete,
    }
}

fn fresh(changed_at: Option<i64>) -> Freshness {
    Freshness {
        changed_at,
        is_importing: false,
    }
}

fn report() -> Request {
    Request::Report(report_request("UTC"))
}

fn report_request(time_zone: &str) -> ReportRequest {
    ReportRequest {
        filter: Filter::new(time_zone, DateRange::default()),
        by: Dimension::Tool,
    }
}

fn session_request(id: &str, sync: bool) -> SessionRequest {
    SessionRequest {
        id: id.to_owned(),
        agent_type: None,
        sync,
    }
}

fn overview_request() -> OverviewRequest {
    OverviewRequest {
        filter: Filter::new("UTC", DateRange::default()),
        stack_by: StackBy::Model,
        now: 0,
    }
}

fn report_of(calls: u64) -> Report {
    Report::Tools(ToolReport {
        period: None,
        total: ToolTotals {
            calls,
            ..ToolTotals::ZERO
        },
        rows: Vec::new(),
    })
}

fn answered(calls: u64, changed_at: Option<i64>) -> Outcome {
    Ok(Answered {
        answer: worker::Answer::Report(report_of(calls)),
        changed_at,
    })
}

fn answer(id: u64, calls: u64) -> Option<ServiceMessage> {
    Some(ServiceMessage::Answer {
        id,
        freshness: fresh(None),
        answer: Answer::Report(report_of(calls)),
    })
}

fn error(id: impl Into<Option<u64>>, error: RequestError) -> Option<ServiceMessage> {
    Some(ServiceMessage::Error { id: id.into(), error })
}

fn subscribed(id: u64, changed_at: Option<i64>) -> Option<ServiceMessage> {
    Some(ServiceMessage::Answer {
        id,
        freshness: fresh(changed_at),
        answer: Answer::Subscribed,
    })
}

fn changed(id: u64, changed_at: i64) -> Option<ServiceMessage> {
    Some(ServiceMessage::Changed {
        id,
        freshness: fresh(Some(changed_at)),
    })
}

fn is_refused<T>(result: Result<T, ClientError>, reason: RequestError) -> bool {
    matches!(result, Err(ClientError::Refused(error)) if error == reason)
}

#[test]
fn an_answer_says_how_fresh_it_is() {
    let service = Service::start();
    let client = service.client();
    assert_eq!(*client.service(), Hello::own());

    for changed_at in [Some(1_766_700_000_000), None] {
        let pending = client.report(report_request("UTC"), None).unwrap();
        service.next_job().finish(answered(7, changed_at));

        let answer = pending.wait().unwrap();
        assert_eq!(answer.value, report_of(7));
        assert_eq!(answer.freshness, fresh(changed_at));
    }
}

#[test]
fn an_answer_to_something_else_is_not_taken_for_one() {
    let service = Service::start();
    let client = service.client();

    let pending = client.overview(overview_request(), None).unwrap();
    service.next_job().finish(answered(7, None));

    assert!(matches!(pending.wait(), Err(ClientError::InvalidAnswer)));
}

#[test]
fn several_requests_are_answered_in_any_order() {
    let service = Service::start();
    let client = service.client();
    let pending = [(); 3].map(|()| client.report(report_request("UTC"), None).unwrap());
    let jobs = [(); 3].map(|()| service.next_job());

    for (calls, job) in jobs.into_iter().enumerate().rev() {
        job.finish(answered(calls as u64, None));
    }

    for (calls, pending) in pending.into_iter().enumerate() {
        assert_eq!(pending.wait().unwrap().value, report_of(calls as u64));
    }
}

#[test]
fn a_request_that_fails_says_why_and_whether_to_try_again() {
    use supervisor::RequestError as Supervised;

    let service = Service::start();
    let client = service.client();
    for (failure, reason) in [
        (Supervised::Preparing, RequestError::Preparing),
        (Supervised::TimedOut, RequestError::TimedOut),
        (Supervised::Crashed, RequestError::AnalyticsFailed),
        (Supervised::InvalidReply, RequestError::AnalyticsFailed),
        (
            Supervised::NotStarted(std::io::ErrorKind::NotFound),
            RequestError::AnalyticsFailed,
        ),
        (Supervised::Failed(Failure::CopyInUse), RequestError::AnalyticsFailed),
        (Supervised::Failed(Failure::Copy), RequestError::AnalyticsFailed),
        (Supervised::Failed(Failure::Database), RequestError::AnalyticsFailed),
        (
            Supervised::Failed(Failure::SqliteDatabase),
            RequestError::AnalyticsBlocked,
        ),
        (
            Supervised::Refused(Refusal::AnswerTooLarge),
            RequestError::AnswerTooLarge,
        ),
        (
            Supervised::Refused(Refusal::UnknownTimeZone),
            RequestError::UnknownTimeZone,
        ),
        (
            Supervised::Refused(Refusal::DatesOutOfOrder),
            RequestError::DatesOutOfOrder,
        ),
        (Supervised::Refused(Refusal::PeriodTooLong), RequestError::PeriodTooLong),
        (
            Supervised::Refused(Refusal::DateOutOfRange),
            RequestError::DateOutOfRange,
        ),
        (Supervised::Refused(Refusal::GroupNotFound), RequestError::GroupNotFound),
        (Supervised::Refused(Refusal::TotalTooLarge), RequestError::TotalTooLarge),
        (Supervised::TooLarge, RequestError::RequestTooLarge),
    ] {
        assert_eq!(reason.is_retryable(), failure.is_retryable(), "{failure:?}");
        let pending = client.report(report_request("UTC"), None).unwrap();
        service.next_job().finish(Err(failure));
        assert!(is_refused(pending.wait(), reason), "{reason:?}");
    }
}

#[test]
fn once_the_analytics_have_stopped_a_request_may_be_tried_again_later() {
    let mut service = Service::start();
    let client = service.client();
    let pending = client.report(report_request("UTC"), None).unwrap();
    drop(service.next_job());
    assert!(is_refused(pending.wait(), RequestError::Stopping));

    (_, service.analytics) = mpsc::channel();
    let pending = client.report(report_request("UTC"), None).unwrap();

    assert!(is_refused(pending.wait(), RequestError::Stopping));
    assert!(RequestError::Stopping.is_retryable());
}

#[test]
fn a_request_takes_the_place_of_the_last_one_in_its_slot() {
    let service = Service::start();
    let client = service.raw_client();
    client.ask(1, Some("page"), report());
    client.ask(2, Some("sidebar"), report());
    client.ask(3, None, report());
    let [replaced, other, without_slot] = [(); 3].map(|()| service.next_job());

    client.ask(4, Some("page"), report());

    assert_eq!(service.next_cancelled(), replaced.id);
    let current = service.next_job();
    assert_eq!(client.next(), error(1, RequestError::Superseded));
    replaced.finish(answered(1, None));
    for (id, job) in [(2, other), (3, without_slot), (4, current)] {
        job.finish(answered(id, None));
        assert_eq!(client.next(), answer(id, id));
    }

    client.ask(5, Some("page"), report());
    service.next_job().finish(answered(5, None));
    assert_eq!(client.next(), answer(5, 5));
}

#[test]
fn a_slot_belongs_to_one_connection() {
    let service = Service::start();
    let clients = [(); 2].map(|()| service.client());

    let pending = clients.each_ref().map(|client| {
        let pending = client.report(report_request("UTC"), Some("page")).unwrap();
        (pending, service.next_job())
    });

    for (pending, job) in pending {
        job.finish(answered(1, None));
        pending.wait().unwrap();
    }
}

#[test]
fn a_client_that_leaves_ends_its_requests() {
    let service = Service::start();
    let client = service.raw_client();
    client.ask(1, None, report());
    client.ask(2, Some("page"), report());
    let jobs = [(); 2].map(|()| service.next_job());

    drop(client);

    for job in &jobs {
        assert_eq!(service.next_cancelled(), job.id);
    }
    for job in jobs {
        job.finish(answered(1, None));
    }
    service.assert_answers();
}

#[test]
fn a_client_that_leaves_in_the_middle_of_a_message_does_no_harm() {
    let service = Service::start();
    let mut message = Vec::new();
    let frame = Frame::new(&ClientMessage {
        id: 1,
        slot: None,
        request: report(),
    });
    frame.unwrap().write(&mut message).unwrap();
    for length in [1, 4, message.len() - 1] {
        let client = service.raw_client();
        client.send_bytes(&message[..length]);
        drop(client);
    }
    let silent = service.silent_client();
    (&silent).write_all(&message[..3]).unwrap();
    drop(silent);

    service.assert_answers();
}

impl Service {
    /// Also that nothing else has been asked of the analytics before.
    #[track_caller]
    fn assert_answers(&self) {
        let client = self.client();
        let pending = client.report(report_request("UTC"), None).unwrap();
        self.next_job().finish(answered(42, None));
        assert_eq!(pending.wait().unwrap().value, report_of(42));
    }
}

#[test]
fn a_message_that_cannot_be_understood_is_refused_without_being_quoted() {
    let service = Service::start();
    let client = service.raw_client();
    for message in [
        r#"{"id":8,"request":"secret"}"#,
        r#"{"id":8,"request":{"secret":{}}}"#,
        r#"{"id":8,"request":{"report":{"filter":"secret"}}}"#,
        r#"{"id":8,"slot":["secret"],"request":"changes.subscribe"}"#,
        r#"{"id":8}"#,
    ] {
        client.send_bytes(&(message.len() as u32).to_le_bytes());
        client.send_bytes(message.as_bytes());
        let answer = frame::read_body(&mut &client.0, MAX_FRAME_BYTES).unwrap().unwrap();
        assert_eq!(
            str::from_utf8(&answer).unwrap(),
            r#"{"error":{"id":8,"error":"not_understood"}}"#
        );
    }
    client.ask(9, None, report());
    service.next_job().finish(answered(1, None));
    assert_eq!(client.next(), answer(9, 1));
}

#[test]
fn a_client_that_makes_no_sense_is_told_so_and_sent_away() {
    let service = Service::start();
    for message in ["secret", "", "[]", r#"{"id":"secret"}"#, r#"{"id":-1}"#] {
        let client = service.raw_client();
        client.send_bytes(&(message.len() as u32).to_le_bytes());
        client.send_bytes(message.as_bytes());
        assert_eq!(client.next(), error(None, RequestError::NotUnderstood), "{message}");
        assert_eq!(client.next(), None);
    }
    let silent = service.silent_client();
    (&silent).write_all(b"\x06\0\0\0secret").unwrap();
    let mut hello = Vec::new();
    (&silent).read_to_end(&mut hello).unwrap();
    assert!(!String::from_utf8_lossy(&hello).contains("secret"));
    service.assert_answers();
}

#[test]
fn a_request_that_is_too_large_is_refused_before_it_is_read() {
    let service = Service::start();
    for length in [MAX_REQUEST_BYTES + 1, u32::MAX] {
        let client = service.raw_client();
        client.send_bytes(&length.to_le_bytes());
        assert_eq!(client.next(), error(None, RequestError::RequestTooLarge));
        assert_eq!(client.next(), None);
    }

    let client = service.client();
    let too_large = report_request(&"x".repeat(MAX_REQUEST_BYTES as usize));
    assert!(is_refused(
        client.report(too_large, None),
        RequestError::RequestTooLarge
    ));
    let envelope = Frame::new(&ClientMessage {
        id: 1,
        slot: None,
        request: Request::Report(report_request("")),
    });
    let mut bytes = Vec::new();
    envelope.unwrap().write(&mut bytes).unwrap();
    let room = MAX_REQUEST_BYTES as usize - (bytes.len() - 4);
    let pending = client.report(report_request(&"x".repeat(room)), None).unwrap();
    service.next_job().finish(answered(1, None));
    pending.wait().unwrap();
}

#[test]
fn an_answer_that_is_too_large_is_refused() {
    let service = Service::start();
    let client = service.client();
    let pending = client.report(report_request("UTC"), None).unwrap();

    service.next_job().finish(large_answer(MAX_FRAME_BYTES as usize));

    assert!(is_refused(pending.wait(), RequestError::AnswerTooLarge));
    service.assert_answers();
}

fn large_answer(bytes: usize) -> Outcome {
    let row = ToolRow {
        tool: Tool {
            name: "x".repeat(bytes),
            kind: ToolKind::Other,
            mcp_server: None,
        },
        totals: ToolTotals::ZERO,
    };
    let report = Report::Tools(ToolReport {
        period: None,
        total: ToolTotals::ZERO,
        rows: vec![row],
    });
    Ok(Answered {
        answer: worker::Answer::Report(report),
        changed_at: None,
    })
}

#[test]
fn another_version_can_do_nothing_but_stop_the_service() {
    let service = Service::start();
    let stream = service.silent_client();
    let other = Hello {
        protocol_version: PROTOCOL_VERSION + 1,
        ..Hello::own()
    };
    let client = RawClient(stream);
    client.send(&Frame::new(&other).unwrap());
    let hello: Hello = frame::read(&mut &client.0).unwrap().unwrap();
    assert_eq!(hello, Hello::own());

    client.ask(1, None, report());
    client.ask(2, None, Request::SubscribeToChanges);
    client.ask(3, None, Request::Stop);

    assert_eq!(client.next(), error(1, RequestError::NotUnderstood));
    assert_eq!(client.next(), error(2, RequestError::NotUnderstood));
    assert_eq!(client.next(), Some(ServiceMessage::Stopping { id: 3 }));
}

#[test]
fn a_client_that_leaves_without_reading_still_stops_the_service() {
    for answers in [0, 1, 5] {
        let service = Service::start();
        let client = service.raw_client();
        for id in 0..answers {
            client.ask(id, None, report());
            service.next_job().finish(large_answer(MORE_THAN_FITS));
        }
        client.ask(answers, None, Request::Stop);
        // Requests are read in order, so the stop has been read once this one has.
        client.ask(answers + 1, None, report());
        let _job = service.next_job();

        drop(client);

        assert!(service.inbox.is_told_to_stop_within(PATIENCE), "{answers}");
    }
}

#[test]
fn a_client_that_does_not_read_is_only_read_from_up_to_a_limit() {
    let service = Service::start();
    let client = service.raw_client();
    let other = service.client();

    thread::scope(|scope| {
        let asking = scope.spawn(|| {
            for id in 0..10_000 {
                let slot = None;
                let frame = Frame::new(&ClientMessage {
                    id,
                    slot,
                    request: report(),
                });
                if frame.unwrap().write(&mut &client.0).is_err() {
                    return;
                }
            }
        });
        let jobs: Vec<_> = (0..MOST_UNFINISHED).map(|_| service.next_job()).collect();
        for job in jobs {
            job.finish(large_answer(MORE_THAN_FITS));
        }
        // One of them is being written, and so makes room for another.
        let last = service.next_job();

        // Were more read than that, they would come before this one.
        let pending = other.report(report_request("UTC"), None).unwrap();
        service.next_job().finish(answered(2, None));

        assert_eq!(pending.wait().unwrap().value, report_of(2));
        drop(last);
        client.0.close();
        asking.join().unwrap();
    });
}

#[test]
fn a_subscriber_is_told_of_the_last_change_but_not_of_each() {
    let service = Service::start();
    service.change(1);
    let client = service.raw_client();
    client.ask(1, None, Request::SubscribeToChanges);
    assert_eq!(client.next(), subscribed(1, Some(1_001)));

    service.change(1);
    service.change(2);
    assert_eq!(client.next(), changed(1, 1_002));
    for number in 3..=50 {
        service.change(number);
    }

    let notices = std::iter::from_fn(|| client.next()).take_while(|notice| *notice != changed(1, 1_050).unwrap());
    assert!(notices.count() < 47);
    client.ask(2, None, report());
    service.next_job().finish(answered(1, None));
    assert_eq!(client.next(), answer(2, 1));
}

#[test]
fn a_new_subscription_ends_the_last_one() {
    let service = Service::start();
    let client = service.raw_client();
    client.ask(1, Some("page"), Request::SubscribeToChanges);
    assert_eq!(client.next(), subscribed(1, None));

    client.ask(2, Some("changes"), Request::SubscribeToChanges);
    assert_eq!(client.next(), error(1, RequestError::Superseded));
    assert_eq!(client.next(), subscribed(2, None));
    service.change(1);
    assert_eq!(client.next(), changed(2, 1_001));

    client.ask(3, Some("changes"), report());
    assert_eq!(client.next(), error(2, RequestError::Superseded));
    service.change(2);
    service.next_job().finish(answered(1, None));
    assert_eq!(client.next(), answer(3, 1));
}

#[test]
fn the_client_hears_of_changes_beside_its_answers() {
    let service = Service::start();
    let client = service.client();
    let changes = client.subscribe_to_changes().unwrap();
    assert_eq!(changes.next().unwrap(), fresh(None));

    let pending = client.report(report_request("UTC"), None).unwrap();
    service.change(5);
    assert_eq!(changes.next().unwrap(), fresh(Some(1_005)));
    service.next_job().finish(answered(1, Some(1_005)));
    assert_eq!(pending.wait().unwrap().freshness.changed_at, Some(1_005));

    let newer = client.subscribe_to_changes().unwrap();
    assert_eq!(newer.next().unwrap(), fresh(Some(1_005)));
    assert!(is_refused(changes.next(), RequestError::Superseded));
    drop(client);
    assert!(matches!(newer.next(), Err(ClientError::Disconnected)));
}

#[test]
fn a_subscriber_hears_when_an_import_begins_and_ends() {
    let service = Service::start();
    let client = service.client();
    let changes = client.subscribe_to_changes().unwrap();
    changes.next().unwrap();

    for is_importing in [true, false] {
        service.importing(is_importing);
        let changed_at = None;
        assert_eq!(
            changes.next().unwrap(),
            Freshness {
                changed_at,
                is_importing
            }
        );
    }
}

#[test]
fn a_subscriber_hears_of_news_in_the_status_at_most_twice_a_second() {
    let service = Service::start();
    let client = service.client();
    let changes = client.subscribe_to_changes().unwrap();
    changes.next().unwrap();
    service.change(1);
    assert_eq!(changes.next().unwrap(), fresh(Some(1_001)));

    let started = Instant::now();
    for since in 0..25 {
        service.status.note_reindex(None, since);
        service.changes.tell_of_status(&service.status);
        service.status.note_reindexed("home", 1);
        service.changes.tell_of_status(&service.status);
    }

    assert_eq!(changes.next().unwrap(), fresh(Some(1_001)));
    assert!(started.elapsed() >= TIME_BETWEEN_NOTICES - Duration::from_millis(100));
    service.change(2);
    assert_eq!(changes.next().unwrap(), fresh(Some(1_002)));
}

#[test]
fn an_answer_is_incomplete_if_an_import_was_under_way_at_any_time() {
    let service = Service::start();
    let client = service.client();
    for (before, after) in [(false, false), (true, false), (false, true), (true, true)] {
        service.importing(before);
        let pending = client.report(report_request("UTC"), None).unwrap();
        let job = service.next_job();
        service.importing(after);
        job.finish(answered(1, None));

        let freshness = pending.wait().unwrap().freshness;
        assert_eq!(freshness.is_importing, before || after, "{before} {after}");
    }
}

#[test]
fn the_status_is_answered_without_the_analytics() {
    let service = Service::start();
    service.importing(true);
    let client = service.client();
    let _waiting = client.report(report_request("UTC"), None).unwrap();

    let status = client.status().unwrap().wait().unwrap();

    assert_eq!(status.value.folders.state, service.folder.path().display().to_string());
    assert!(status.freshness.is_importing);
    drop(service.next_job());
    assert!(service.analytics.try_recv().is_err());
}

#[test]
fn a_subscriber_that_does_not_read_holds_up_nobody() {
    let service = Service::start();
    let stuck = service.raw_client();
    stuck.ask(1, None, Request::SubscribeToChanges);
    let client = service.client();
    let changes = client.subscribe_to_changes().unwrap();
    changes.next().unwrap();

    for number in 1..100_000 {
        service.change(number);
    }

    let last = 1_000 + 99_999;
    while changes.next().unwrap().changed_at != Some(last) {}
}

#[test]
fn silent_clients_make_room_for_others() {
    let service = Service::start();
    let _silent: Vec<_> = (0..MOST_CONNECTIONS + 8).map(|_| service.silent_client()).collect();

    let clients: Vec<_> = (0..MOST_CONNECTIONS).map(|_| service.client()).collect();
    // One that is answered has certainly been greeted.
    let assert_all_are_answered = || {
        for client in &clients {
            let pending = client.report(report_request("UTC"), None).unwrap();
            service.next_job().finish(answered(1, None));
            pending.wait().unwrap();
        }
    };

    assert_all_are_answered();
    assert!(matches!(
        Client::connect(service.folder.path()),
        Err(ClientError::Disconnected)
    ));
    assert_all_are_answered();
    drop(clients);
    let started = Instant::now();
    while Client::connect(service.folder.path()).is_err() {
        assert!(started.elapsed() < PATIENCE);
    }
}

#[test]
fn stopping_waits_for_no_client() {
    let mut service = Service::start();
    let silent = service.silent_client();
    let idle = service.raw_client();
    let waiting = service.client();
    let pending = waiting.report(report_request("UTC"), None).unwrap();
    let _job = service.next_job();
    let stuck = service.raw_client();
    for id in 0..MOST_UNFINISHED as u64 {
        stuck.ask(id, None, report());
        service.next_job().finish(large_answer(MORE_THAN_FITS));
    }

    service.listening = None;
    idle.ask(1, None, report());
    service.next_job().finish(answered(1, None));
    assert_eq!(idle.next(), answer(1, 1));

    service.connections = None;
    assert_eq!(idle.next(), None);
    assert!(matches!(pending.wait(), Err(ClientError::Disconnected)));
    drop((silent, stuck));
    Service::start_in(service.folder).assert_answers();
}

#[test]
fn nobody_can_connect_once_clients_are_no_longer_listened_for() {
    let mut service = Service::start();

    service.listening = None;

    let client = Stream::connect(service.folder.path());
    assert!(matches!(client, Err(ConnectError::NotRunning)), "{client:?}");
}

#[test]
fn a_client_that_cannot_connect_is_logged_once_until_something_else_is_wrong() {
    let log = CapturedLog::default();
    let mut last = None;
    let (denied, busy) = (ErrorKind::PermissionDenied, ErrorKind::ResourceBusy);

    for (kind, logged) in [(denied, 1), (denied, 1), (busy, 2), (busy, 2), (denied, 3)] {
        log.during(|| log_unless_repeated(&kind.into(), &mut last));

        assert_eq!(log.count("a client could not connect"), logged);
    }
}

#[test]
fn stopping_never_waits_for_a_client_to_come() {
    let (sender, stopped) = mpsc::channel();
    thread::spawn(move || {
        let mut folder = tempfile::tempdir().unwrap();
        for round in 0..500 {
            let service = Service::start_in(folder);
            let _client = (round % 2 == 1).then(|| service.silent_client());
            let Service {
                folder: used,
                listening,
                ..
            } = service;
            drop(listening);
            folder = used;
        }
        sender.send(()).unwrap();
    });

    stopped.recv_timeout(PATIENCE).unwrap();
}

fn project(root_path: &str, host: Option<&str>, display_name: &str) -> Project {
    Project {
        root_path: root_path.to_owned(),
        host: host.map(str::to_owned),
        display_name: display_name.to_owned(),
    }
}

fn price(model: &str, starts_at: i64, input: u64) -> Price {
    Price {
        model: model.to_owned(),
        starts_at,
        rates: TokenRates {
            input,
            output: input * 5,
            cache_read: Some(input / 10),
            cache_write_5m: None,
            cache_write_1h: None,
        },
        long_context: None,
        web_search_nanodollars: None,
        speed_multipliers: BTreeMap::new(),
        inference_region_multipliers: BTreeMap::new(),
    }
}

fn listed(origin: PriceOrigin, is_in_use: bool, price: Price) -> ListedPrice {
    ListedPrice {
        origin,
        is_in_use,
        price,
    }
}

impl Service {
    fn store_prices(&self, origin: PriceOrigin, prices: &[Price]) {
        open_store(&self.folder).replace_prices(origin, prices).unwrap();
    }

    fn prices_at(&self, now: i64) -> Vec<ListedPrice> {
        let client = self.client();
        let pending = client.prices(PricesRequest { now }, None).unwrap();
        pending.wait().unwrap().value
    }

    fn store_session(&self, session: &str, change: impl FnOnce(&mut lustrum_model::Session)) {
        self.store_message("home", session);
        let mut batch = batch("home", session);
        batch.messages.clear();
        change(&mut batch.sessions[0]);
        open_store(&self.folder).apply(&batch).unwrap();
    }
}

#[test]
fn nothing_stored_has_no_prices_projects_or_filter_options() {
    let service = Service::start();
    let client = service.client();

    let prices = client.prices(PricesRequest { now: 100 }, None).unwrap().wait().unwrap();
    let projects = client.projects(None).unwrap().wait().unwrap();
    let options = client.filter_options(None).unwrap().wait().unwrap();

    assert_eq!((prices.value, prices.freshness), (Vec::new(), fresh(None)));
    assert_eq!((projects.value, projects.freshness), (Vec::new(), fresh(None)));
    assert_eq!(
        (options.value, options.freshness),
        (FilterOptions::default(), fresh(None))
    );
}

#[test]
fn sessions_are_found_by_their_titles_through_a_client() {
    let service = Service::start();
    let orchard = project("/home/sam/orchard", None, "orchard");
    service.store_session("session-1", |session| {
        session.title = Some("Prune the pears".to_owned());
        session.project = Some(orchard.clone());
    });
    service.store_session("session-2", |session| session.title = Some("Mend the barn".to_owned()));
    let request = FindSessionsRequest {
        text: "PEAR".to_owned(),
        limit: 10,
    };

    let found = service
        .client()
        .find_sessions(request, Some("palette"))
        .unwrap()
        .wait()
        .unwrap();

    let found: Vec<_> = found
        .value
        .into_iter()
        .map(|found| (found.session.id, found.title, found.project))
        .collect();
    let expected = (
        "session-1".to_owned(),
        Some("Prune the pears".to_owned()),
        Some(orchard),
    );
    assert_eq!(found, [expected]);
}

#[test]
fn what_a_filter_can_choose_from_is_answered_through_a_client() {
    let service = Service::start();
    service.store_message("home", "session-1");
    let mut with_branch = batch("home", "session-2");
    for message in &mut with_branch.messages {
        message.location = Some(Location {
            host: None,
            directory: "/home/sam/orchard".to_owned(),
            branch: Some("pears".to_owned()),
            worktree: None,
            guessed_worktree: None,
        });
    }
    open_store(&service.folder).apply(&with_branch).unwrap();

    let options = service
        .client()
        .filter_options(Some("filters"))
        .unwrap()
        .wait()
        .unwrap()
        .value;

    let expected = FilterOptions {
        branches: vec!["pears".to_owned()],
        ..FilterOptions::default()
    };
    assert_eq!(options, expected);
}

#[test]
fn a_session_is_answered_while_the_filter_options_are_read() {
    let service = Service::start();
    service.store_message("home", "session-1");
    service.while_the_filter_options_are_read(|_in_use| {
        let client = service.raw_client();

        client.ask(1, None, Request::Session(session_request("session-1", false)));

        let answer = client.next();
        assert!(matches!(
            answer,
            Some(ServiceMessage::Answer {
                id: 1,
                answer: Answer::Session(_),
                ..
            })
        ));
    });
}

#[test]
fn every_project_of_a_session_is_listed_once_by_name_and_place() {
    let service = Service::start();
    let orchard = project("/home/sam/orchard", None, "orchard");
    let elsewhere = project("/srv/orchard", None, "orchard");
    let in_wsl = project("/home/sam/orchard", Some("ubuntu (WSL)"), "orchard");
    let barn = project("/home/sam/work/barn", None, "Barn");
    let attic = project("/home/sam/work/attic", None, "attic");
    let guess = project("/home/sam/work/barn/hay", None, "hay");
    for (number, its_project) in (1..).zip([&elsewhere, &in_wsl, &orchard, &orchard]) {
        service.store_session(&format!("session-{number}"), |stored| {
            stored.project = Some(its_project.clone());
        });
    }
    service.store_session("session-5", |stored| stored.guessed_project = Some(guess));
    service.store_session("session-5", |stored| stored.project = Some(barn.clone()));
    service.store_session("session-6", |_| {});
    service.store_session("session-7", |stored| stored.project = Some(attic.clone()));
    service.importing(true);
    service.change(1);
    let client = service.client();
    let _waiting = client.report(report_request("UTC"), None).unwrap();
    drop(service.next_job());

    let answer = client.projects(None).unwrap().wait().unwrap();

    assert_eq!(answer.value, [attic, barn, orchard, in_wsl, elsewhere]);
    let last_change = open_store(&service.folder).last_change().unwrap().unwrap();
    assert_eq!(answer.freshness.changed_at, Some(last_change.stored_at));
    assert!(answer.freshness.is_importing);
}

#[test]
fn the_prices_in_use_and_those_that_start_later_are_listed_with_their_origins() {
    let service = Service::start();
    let mut bundled = price("model-a", 10, 1_000);
    bundled.long_context = Some(LongContext {
        threshold_tokens: 200_000,
        rates: price("model-a", 10, 2_000).rates,
    });
    bundled.web_search_nanodollars = Some(7);
    bundled.speed_multipliers.insert("fast".to_owned(), 6_000_000);
    bundled.inference_region_multipliers.insert("us".to_owned(), 1_100_000);
    let replaced = price("model-a", 0, 900);
    let next = price("model-a", 300, 3_000);
    let of_the_same_change = price("model-a", 300, 3_100);
    let downloaded = price("model-b", 50, 4_000);
    service.store_prices(PriceOrigin::Downloaded, &[of_the_same_change, downloaded.clone()]);
    let own = price("model-c", 0, 5_000);
    let own_later = price("model-d", 200, 6_000);
    let hidden = price("model-c", 400, 7_000);
    service.store_prices(PriceOrigin::Override, &[own.clone(), own_later.clone()]);
    let before_it = price("model-d", 20, 8_000);
    let future_only = price("model-e", 500, 9_000);
    service.store_prices(
        PriceOrigin::Bundled,
        &[
            replaced,
            bundled.clone(),
            next.clone(),
            hidden,
            before_it.clone(),
            future_only.clone(),
        ],
    );

    let listed_at = |now, next_is_in_use| {
        let mut expected = vec![
            listed(PriceOrigin::Downloaded, true, downloaded.clone()),
            listed(PriceOrigin::Override, true, own.clone()),
            listed(PriceOrigin::Override, true, own_later.clone()),
            listed(PriceOrigin::Bundled, true, future_only.clone()),
        ];
        let of_model_a = if next_is_in_use {
            vec![listed(PriceOrigin::Bundled, true, next.clone())]
        } else {
            vec![
                listed(PriceOrigin::Bundled, true, bundled.clone()),
                listed(PriceOrigin::Bundled, false, next.clone()),
            ]
        };
        expected.splice(0..0, of_model_a);
        assert_eq!(service.prices_at(now), expected, "{now}");
    };
    listed_at(299, false);
    listed_at(300, true);
    assert_eq!(
        service.prices_at(100)[3..6],
        [
            listed(PriceOrigin::Override, true, own),
            listed(PriceOrigin::Bundled, true, before_it),
            listed(PriceOrigin::Override, false, own_later),
        ]
    );
}

#[test]
fn a_withdrawn_price_is_not_listed() {
    let service = Service::start();
    let mut kept = price("model-a", 10, 1_000);
    kept.speed_multipliers.insert("fast".to_owned(), 6_000_000);
    service.store_prices(PriceOrigin::Bundled, &[kept.clone(), price("model-a", 300, 2_000)]);
    service.store_prices(PriceOrigin::Override, &[price("model-b", 0, 3_000)]);

    kept.speed_multipliers.clear();
    service.store_prices(PriceOrigin::Bundled, &[kept.clone()]);
    service.store_prices(PriceOrigin::Override, &[]);

    assert_eq!(service.prices_at(100), [listed(PriceOrigin::Bundled, true, kept)]);
}

#[test]
fn a_newer_request_in_its_slot_supersedes_prices_that_are_still_to_be_read() {
    let service = Service::start();
    service.store_message("home", "session-1");
    service.while_the_database_is_in_use(|in_use| {
        let client = service.raw_client();

        client.ask(1, Some("page"), Request::Prices(PricesRequest { now: 0 }));
        client.ask(2, Some("page"), Request::Projects);

        assert_eq!(client.next(), error(1, RequestError::Superseded));
        drop(in_use);
        let answer = Answer::Projects(Vec::new());
        assert!(matches!(client.next(), Some(ServiceMessage::Answer { id: 2, answer: given, .. }) if given == answer));
    });
}

#[test]
fn a_session_is_answered_while_the_analytics_are_busy() {
    let service = Service::start();
    service.store_message("home", "session-1");
    let client = service.client();
    let _waiting = client.report(report_request("UTC"), None).unwrap();
    drop(service.next_job());

    let answer = client
        .session(session_request("session-1", false), None)
        .unwrap()
        .wait()
        .unwrap();

    let last_change = open_store(&service.folder).last_change().unwrap().unwrap();
    assert_eq!(answer.freshness.changed_at, Some(last_change.stored_at));
    assert_eq!(answer.value.summary.session.id, "session-1");
    assert_eq!(answer.value.context_tokens, Some(5));
    assert_eq!(answer.value.is_synced, None);
    let unknown = client.session(session_request("session-2", false), None).unwrap();
    assert!(is_refused(unknown.wait(), RequestError::UnknownSession));
    assert!(service.analytics.try_recv().is_err());
    assert!(service.inbox.next_sync_within(Duration::ZERO).is_none());
}

#[test]
fn a_session_says_whether_something_is_being_imported_and_none_is_unknown_until_then() {
    let service = Service::start();
    service.store_message("home", "session-1");
    let client = service.client();
    let ask = |id, sync| client.session(session_request(id, sync), None).unwrap();

    for is_importing in [true, false] {
        service.importing(is_importing);
        let answer = ask("session-1", false).wait().unwrap();
        assert_eq!(
            (answer.freshness.is_importing, answer.value.is_synced),
            (is_importing, None)
        );
        let expected = if is_importing {
            RequestError::SessionNotReadYet
        } else {
            RequestError::UnknownSession
        };
        assert!(is_refused(ask("session-2", false).wait(), expected));
    }

    // Every source has been asked for this very session, whatever else it still has to read.
    service.importing(true);
    let pending = ask("session-2", true);
    let waiter = service.next_sync("session-2");
    waiter.tell(begun(&["home"]));
    waiter.tell(done("home"));
    drop(waiter);
    assert!(is_refused(pending.wait(), RequestError::UnknownSession));
}

#[test]
fn a_session_says_that_an_import_is_under_way_if_one_begins_or_ends_while_it_is_read() {
    let service = Service::start();
    service.store_message("home", "session-1");
    let lookups = service.lookups.as_ref().unwrap();
    let desk = lookups.desk(service.inbox.syncer(), Arc::clone(&service.changes));

    for was_importing in [true, false] {
        service.importing(was_importing);
        let is_wanted = || {
            service.importing(!was_importing);
            true
        };
        let answer = desk.session(&session_request("session-1", false), None, is_wanted);

        let (_, freshness) = answer.unwrap();
        assert!(freshness.is_importing, "{was_importing}");
    }
}

fn begun(sources: &[&str]) -> SyncNews {
    SyncNews::Begun {
        sources: sources.iter().map(|source| (*source).to_owned()).collect(),
        unsettled: BTreeSet::new(),
    }
}

fn done(source: &str) -> SyncNews {
    SyncNews::Done {
        source: source.to_owned(),
    }
}

#[test]
fn a_sync_waits_for_every_followed_source_that_has_the_session_and_no_other() {
    let service = Service::start();
    for source in ["away", "home", "forgotten"] {
        service.store_message(source, "session-1");
    }
    let client = service.raw_client();
    let followed = ["away", "elsewhere", "hanging", "home"];

    client.ask(1, None, Request::Session(session_request("session-1", true)));
    let waiter = service.next_sync("session-1");
    waiter.tell(begun(&followed));
    waiter.tell(done("elsewhere"));
    waiter.tell(done("home"));
    // It would come before this one if it didn't wait.
    thread::sleep(Duration::from_millis(200));
    client.ask(2, None, Request::Session(session_request("session-1", false)));
    let (first, unsynced) = client.next_session();
    waiter.tell(done("away"));
    let (second, synced) = client.next_session();

    assert_eq!((first, unsynced.is_synced), (2, None));
    assert_eq!((second, synced.is_synced), (1, Some(true)));
}

#[test]
fn a_sync_waits_for_a_source_that_may_have_the_session_again() {
    let service = Service::start();
    for source in ["away", "home"] {
        service.store_message(source, "session-1");
    }
    let mut store = open_store(&service.folder);
    let items = store.source_items("home").unwrap().into_iter().map(|item| item.name);
    store.mark_expired("home", items).unwrap();
    drop(store);
    let client = service.client();

    for (unsettled, is_synced) in [(vec!["home"], false), (vec![], true)] {
        let request = session_request("session-1", true);
        let pending = client.session(request, None).unwrap();
        let waiter = service.next_sync("session-1");
        waiter.tell(SyncNews::Begun {
            sources: ["away", "home"].map(str::to_owned).into(),
            unsettled: unsettled.into_iter().map(str::to_owned).collect(),
        });
        waiter.tell(done("away"));
        drop(waiter);
        assert_eq!(pending.wait().unwrap().value.is_synced, Some(is_synced));
    }
}

#[test]
fn an_answer_says_if_a_sync_took_too_long_or_failed() {
    let service = Service::start();
    service.store_message("home", "session-1");
    let client = service.client();
    let ask = |id| client.session(session_request(id, true), None).unwrap();

    let pending = ask("session-1");
    let hanging = service.next_sync("session-1");
    assert_eq!(pending.wait().unwrap().value.is_synced, Some(false));
    drop(hanging);

    let pending = ask("session-1");
    service.next_sync("session-1").tell(begun(&["home"]));
    assert_eq!(pending.wait().unwrap().value.is_synced, Some(false));

    let pending = ask("session-2");
    service.next_sync("session-2").tell(begun(&["home"]));
    assert!(is_refused(pending.wait(), RequestError::SessionNotReadYet));
}

#[test]
fn a_sync_says_nothing_about_a_source_that_is_followed_since() {
    let service = Service::start();
    service.store_message("home", "session-1");
    let client = service.client();
    let ask = |id| client.session(session_request(id, true), None).unwrap();
    let finish = |id, has_changed| {
        let waiter = service.next_sync(id);
        waiter.tell(begun(&["home"]));
        if has_changed {
            service.inbox.note_other_sources();
        }
        waiter.tell(done("home"));
    };

    for has_changed in [true, false] {
        let pending = ask("session-1");
        finish("session-1", has_changed);
        assert_eq!(pending.wait().unwrap().value.is_synced, Some(!has_changed));
    }

    let pending = ask("session-2");
    finish("session-2", true);
    assert!(is_refused(pending.wait(), RequestError::SessionNotReadYet));
}

#[test]
fn a_session_that_no_source_has_after_a_sync_does_not_exist() {
    let service = Service::start();
    let client = service.client();
    let pending = client.session(session_request("session-1", true), None).unwrap();
    let waiter = service.next_sync("session-1");
    waiter.tell(begun(&["home"]));
    waiter.tell(done("home"));
    drop(waiter);

    let error = pending.wait().unwrap_err();

    assert!(!error.is_retryable());
    assert!(matches!(error, ClientError::Refused(RequestError::UnknownSession)));
}

#[track_caller]
fn wait_until_nobody_waits(waiter: &Waiter) {
    let start = Instant::now();
    while waiter.is_waiting() {
        // Far less than a sync may take.
        assert!(start.elapsed() < Duration::from_secs(1));
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_superseded_session_waits_for_its_sync_no_longer() {
    let service = Service::start();
    service.store_message("home", "session-1");
    let client = service.client();
    let ask = |sync| {
        client
            .session(session_request("session-1", sync), Some("page"))
            .unwrap()
    };

    let first = ask(true);
    let hanging = service.next_sync("session-1");
    assert!(hanging.is_waiting());
    let second = ask(false);

    assert!(is_refused(first.wait(), RequestError::Superseded));
    assert_eq!(second.wait().unwrap().value.summary.session.id, "session-1");
    wait_until_nobody_waits(&hanging);

    let _third = ask(true);
    let hanging = service.next_sync("session-1");
    drop(client);
    wait_until_nobody_waits(&hanging);
}

/// Each of them would otherwise keep a thread for as long as a sync may take.
#[test]
fn any_number_of_syncs_in_one_slot_keep_few_threads() {
    const MOST: u64 = MOST_UNFINISHED as u64;
    let service = Service::start();
    service.store_message("home", "session-1");
    let client = service.raw_client();
    let ask = |id| client.ask(id, Some("page"), Request::Session(session_request("session-1", true)));
    let end_sync = || {
        let waiter = service.next_sync("session-1");
        waiter.tell(begun(&["home"]));
        waiter.tell(done("home"));
        waiter
    };

    let mut waiters = Vec::new();
    service.while_the_database_is_in_use(|in_use| {
        // Once its sync has ended, a lookup waits for the database, even if it is superseded.
        for id in 1..MOST {
            ask(id);
            waiters.push(end_sync());
            if id > 1 {
                assert_eq!(client.next(), error(id - 1, RequestError::Superseded));
            }
        }
        ask(MOST);
        assert_eq!(client.next(), error(MOST - 1, RequestError::Superseded));
        // This sync goes on, so only the end of a superseded lookup makes room.
        waiters.push(service.next_sync("session-1"));
        ask(MOST + 1);

        assert!(service.inbox.next_sync_within(Duration::from_millis(200)).is_none());
        assert!(waiters.iter().all(Waiter::is_waiting));
        drop(in_use);
    });

    end_sync();
    assert_eq!(client.next(), error(MOST, RequestError::Superseded));
    let (id, session) = client.next_session();
    assert_eq!((id, session.is_synced), (MOST + 1, Some(true)));
}

#[test]
fn no_session_is_read_once_the_database_must_be_closed() {
    let mut service = Service::start();
    service.store_message("home", "session-1");
    let client = service.client();

    drop(service.lookups.take());

    let pending = client.session(session_request("session-1", false), None).unwrap();
    assert!(is_refused(pending.wait(), RequestError::Stopping));
    let pending = client.prices(PricesRequest { now: 0 }, None).unwrap();
    assert!(is_refused(pending.wait(), RequestError::Stopping));
    let pending = client.projects(None).unwrap();
    assert!(is_refused(pending.wait(), RequestError::Stopping));
    let pending = client.filter_options(None).unwrap();
    assert!(is_refused(pending.wait(), RequestError::Stopping));
    drop(open_store(&service.folder));
    assert!(!database_in(&service.folder).with_extension("db-wal").exists());
}

fn running(id: &str, cost: u64) -> LiveSession {
    LiveSession {
        session: SessionKey {
            agent_type: "agent-a".to_owned(),
            id: id.to_owned(),
        },
        sources: vec!["home".to_owned()],
        state: None,
        title: None,
        project: None,
        started_at: None,
        model: None,
        cost: Some(Cost {
            nanodollars: Some(cost),
            unpriced_tokens: 0,
        }),
        context_tokens: None,
        active_subagents: 0,
        at_work: FirstOf::default(),
    }
}

/// A call that has ended if `ended_at` isn't 0.
fn called(number: i64, ended_at: i64) -> LiveEvent {
    LiveEvent {
        thread: ThreadId::Main,
        subagent_type: None,
        event: LiveEventKind::ToolCall(ToolCallDetail {
            id: number.to_string(),
            tool: "tool-shell".to_owned(),
            descriptor: None,
            started_at: number,
            has_exact_start: true,
            ended_at: (ended_at > 0).then_some(ended_at),
            outcome: None,
            input_bytes: None,
            result_bytes: None,
        }),
    }
}

fn picture_of(update: LiveUpdate) -> LivePicture {
    let mut picture = LivePicture::default();
    picture.apply(update);
    picture
}

fn picture_now(feed: &LiveFeed) -> LivePicture {
    picture_of(feed.update(&mut Known::default()))
}

#[test]
fn a_subscriber_to_live_gets_everything_first_and_then_what_changes() {
    let service = Service::start();
    service.live.set(running("pear", 1), vec![called(1, 0)]);
    let client = service.client();
    let live = client.subscribe_to_live().unwrap();
    let update = |id: &str, cost, events, replaces_events| LiveSessionUpdate {
        summary: running(id, cost),
        events,
        replaces_events,
    };
    let told = |sessions, ended| LiveUpdate { sessions, ended };
    assert_eq!(
        live.next().unwrap(),
        told(vec![update("pear", 1, vec![called(1, 0)], true)], vec![])
    );

    service.live.set(running("pear", 2), vec![called(1, 0), called(2, 0)]);
    assert_eq!(
        live.next().unwrap(),
        told(vec![update("pear", 2, vec![called(2, 0)], false)], vec![])
    );
    service.live.set(running("pear", 2), vec![called(1, 5), called(2, 0)]);
    assert_eq!(
        live.next().unwrap(),
        told(vec![update("pear", 2, vec![called(1, 5)], false)], vec![])
    );
    service.live.set(running("pear", 2), vec![called(2, 0)]);
    assert_eq!(
        live.next().unwrap(),
        told(vec![update("pear", 2, vec![called(2, 0)], true)], vec![])
    );
    service.live.set(running("plum", 3), vec![]);
    service.live.remove(&running("pear", 2).session);
    let mut last = live.next().unwrap();
    if last.ended.is_empty() {
        last.ended = live.next().unwrap().ended;
    }
    assert_eq!(
        last,
        told(vec![update("plum", 3, vec![], true)], vec![running("pear", 0).session])
    );
}

#[test]
fn a_subscriber_to_live_hears_at_most_four_times_a_second_and_never_of_nothing() {
    let service = Service::start();
    let client = service.client();
    let live = client.subscribe_to_live().unwrap();
    assert_eq!(live.next().unwrap(), LiveUpdate::default());
    let started = Instant::now();
    // One that came and went is no news, and neither is one that is as before.
    service.live.set(running("plum", 1), vec![]);
    service.live.remove(&running("plum", 1).session);
    let mut cost = 0;
    let mut notices = 0;
    let mut picture = LivePicture::default();
    while cost < 400 {
        cost += 1;
        service.live.set(running("pear", cost), vec![called(1, 0)]);
        service.live.set(running("pear", cost), vec![called(1, 0)]);
        thread::sleep(Duration::from_millis(3));
    }

    while picture != picture_now(&service.live) {
        let update = live.next().unwrap();
        assert_ne!(update, LiveUpdate::default());
        picture.apply(update);
        notices += 1;
    }

    let most = started.elapsed().as_millis() / TIME_BETWEEN_LIVE_UPDATES.as_millis() + 2;
    assert!(notices >= 2 && notices <= most, "{notices} of at most {most}");
}

#[test]
fn each_client_has_one_subscription_of_each_kind() {
    let service = Service::start();
    let client = service.raw_client();
    let is_live = |message: Option<ServiceMessage>, expected: u64| matches!(message, Some(ServiceMessage::Live { id, .. }) if id == expected);
    client.ask(1, Some("live"), Request::SubscribeToLive);
    assert!(is_live(client.next(), 1));
    client.ask(2, Some("changes"), Request::SubscribeToChanges);
    assert_eq!(client.next(), subscribed(2, None));
    service.live.set(running("pear", 1), vec![]);
    assert!(is_live(client.next(), 1));
    service.change(1);
    assert_eq!(client.next(), changed(2, 1_001));

    client.ask(3, None, Request::SubscribeToLive);
    assert_eq!(client.next(), error(1, RequestError::Superseded));
    assert!(is_live(client.next(), 3));
    client.ask(4, Some("live"), Request::SubscribeToLive);
    assert_eq!(client.next(), error(3, RequestError::Superseded));
    assert!(is_live(client.next(), 4));
    assert!(service.live.is_wanted());
    client.ask(5, Some("live"), report());
    assert_eq!(client.next(), error(4, RequestError::Superseded));
    assert!(!service.live.is_wanted());
    service.live.set(running("pear", 2), vec![]);
    service.next_job().finish(answered(1, None));
    assert_eq!(client.next(), answer(5, 1));
}

#[test]
fn a_client_that_comes_back_has_the_right_picture_again() {
    let service = Service::start();
    service.live.set(running("pear", 1), vec![called(1, 0)]);
    service.live.set(running("plum", 1), vec![]);
    let client = service.client();
    let before = picture_of(client.subscribe_to_live().unwrap().next().unwrap());
    drop(client);

    service.live.remove(&running("plum", 1).session);
    service.live.set(running("pear", 2), vec![called(1, 2), called(3, 0)]);

    let client = service.client();
    let live = client.subscribe_to_live().unwrap();
    let after = picture_of(live.next().unwrap());
    assert_ne!(after, before);
    assert_eq!(after, picture_now(&service.live));
    let again = client.subscribe_to_live().unwrap();
    assert!(is_refused(live.next(), RequestError::Superseded));
    assert_eq!(picture_of(again.next().unwrap()), after);
}

#[test]
fn whatever_a_client_misses_it_ends_with_the_right_picture() {
    let feed = LiveFeed::default();
    let mut clients = [(); 3].map(|()| (Known::default(), LivePicture::default()));
    let mut random = 7_u64;
    let mut next = |below: u64| {
        random = random
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (random >> 33) % below
    };
    let mut calls = BTreeMap::<u64, Vec<(i64, i64)>>::new();
    let mut time = 0;
    for _ in 0..3_000 {
        let id = next(3);
        let name = id.to_string();
        let calls = calls.entry(id).or_default();
        time += 1;
        match next(12) {
            0 => {
                feed.remove(&running(&name, 0).session);
            }
            1 if !calls.is_empty() => {
                calls.remove(next(calls.len() as u64) as usize);
            }
            2..5 if !calls.is_empty() => {
                let index = next(calls.len() as u64) as usize;
                calls[index].1 = time;
            }
            _ => {
                for _ in 0..next(60) {
                    time += 1;
                    calls.push((time, 0));
                }
                let forgotten = calls.len().saturating_sub(2 * LivePicture::MOST_EVENTS);
                calls.drain(..forgotten);
            }
        }
        let events = calls.iter().map(|(from, to)| called(*from, *to)).collect();
        feed.set(running(&name, next(3)), LivePicture::feed_of(events));
        for (index, (known, picture)) in clients.iter_mut().enumerate() {
            if next(1 << (2 * index)) == 0 {
                let update = feed.update(known);
                assert!(update.ended.iter().all(|key| picture.sessions.contains_key(key)));
                picture.apply(update);
                assert_eq!(*picture, picture_now(&feed));
            }
        }
    }
}

#[test]
fn a_subscriber_to_live_waits_until_the_picture_is_up_to_date() {
    let service = Service::start();
    let (told, subscribers) = mpsc::channel();
    service.live.attach(move || told.send(()).unwrap());
    assert!(!service.live.is_wanted());
    let client = service.client();
    let live = client.subscribe_to_live().unwrap();
    subscribers.recv_timeout(PATIENCE).unwrap();
    assert!(service.live.is_wanted());

    service.live.set(running("pear", 1), vec![]);
    service.live.set(running("plum", 1), vec![]);
    service.live.let_subscribers_begin();

    assert_eq!(live.next().unwrap().sessions.len(), 2);
    let again = client.subscribe_to_live().unwrap();
    subscribers.recv_timeout(PATIENCE).unwrap();
    service.live.let_subscribers_begin();
    assert_eq!(again.next().unwrap().sessions.len(), 2);

    drop(client);
    let started = Instant::now();
    while service.live.is_wanted() {
        assert!(started.elapsed() < PATIENCE);
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_subscriber_to_live_that_does_not_read_holds_up_nobody() {
    let service = Service::start();
    let stuck = service.raw_client();
    stuck.ask(1, None, Request::SubscribeToLive);
    let client = service.client();
    let live = client.subscribe_to_live().unwrap();
    let mut picture = picture_of(live.next().unwrap());
    let started = Instant::now();
    let mut longest = Duration::ZERO;
    let mut round = 0;

    // Enough to fill any pipe or socket many times over.
    while started.elapsed() < TIME_BETWEEN_LIVE_UPDATES * 12 {
        round += 1;
        let before = Instant::now();
        for id in 0..20 {
            let events = (0..200).map(|number| called(number, round)).collect();
            service.live.set(running(&id.to_string(), round.unsigned_abs()), events);
        }
        longest = longest.max(before.elapsed());
    }
    while picture != picture_now(&service.live) {
        picture.apply(live.next().unwrap());
    }

    assert!(longest < Duration::from_secs(2), "{longest:?}");
    let pending = client.report(report_request("UTC"), None).unwrap();
    service.next_job().finish(answered(1, None));
    assert!(pending.wait().is_ok());
}
