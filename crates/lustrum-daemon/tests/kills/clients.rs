//! Clients that start `lustrumd` whenever it isn't running, and ask it for everything there is to ask for.

use std::{
    io,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread::{self, ScopedJoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use lustrum_model::{
    CallList, DateRange, DescriptorChoice, DescriptorOrder, Dimension, Direction, EfficiencyRequest, Filter,
    FindSessionsRequest, LiveUpdate, OverviewRequest, PricesRequest, ReportRequest, SessionColumn, SessionRequest,
    SessionsRequest, StackBy, Timestamp, ToolRequest,
};
use lustrum_protocol::{
    Answer, Client, ClientError, Freshness, Request, RequestError, Service, ServiceError, connection::ConnectError,
    frame, frame::Frame,
};
use serde::{Deserialize, Serialize};

use crate::{lustrumd::PATIENCE, random::Random};

pub const MODE: &str = "--ask-with-seed";
pub const TIME_ZONE: &str = "Europe/London";
/// No session is ever called that.
pub const UNKNOWN_SESSION: &str = "5e55dead-0000-4000-8000-000000000001";

/// What a request for it is called.
pub const UNKNOWN_SESSION_NAME: &str = "unknown session";

pub const ASKERS: usize = 3;
const MOST_TIME_BETWEEN_REQUESTS: Duration = Duration::from_millis(20);
const TIME_AFTER_A_FAILURE: Duration = Duration::from_millis(20);
/// The fixtures play on this day.
const DAY: &str = "2026-03-02";
const NOW: Timestamp = 1_772_456_400_000;
const SLOT: &str = "page";

pub fn now() -> Timestamp {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as Timestamp
}

/// What a client tells of itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Said {
    Connected(Call),
    Answered(Box<Answered>),
    /// It was told that something has changed, and then found it.
    ToldOfChange,
    ToldOfRunning(ToldOfRunning),
    Failed {
        call: Call,
        /// When the last call on the same connection began that went well. The connection was still there then.
        last_success: Timestamp,
        problem: Problem,
    },
    /// There was a service to stop.
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Answered {
    pub asker: usize,
    pub call: Call,
    pub request: Request,
    pub answer: Answer,
    pub freshness: Freshness,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToldOfRunning {
    pub subscribed_at: Timestamp,
    pub is_first: bool,
    pub update: LiveUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub what: String,
    pub began: Timestamp,
    pub ended: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    ConnectionLost,
    /// The `lustrumd` that this client had started stopped before it could be reached.
    StartFailed,
    /// No `lustrumd` could be reached for as long as a client tries.
    NotReached(String),
    Stopping,
    Superseded,
    UnknownSession,
    /// What the answer needs isn't there yet.
    Preparing,
    Other(String),
}

impl From<ClientError> for Problem {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Disconnected => Self::ConnectionLost,
            ClientError::Refused(RequestError::Stopping) => Self::Stopping,
            ClientError::Refused(RequestError::UnknownSession | RequestError::SessionNotReadYet) => {
                Self::UnknownSession
            }
            ClientError::Refused(RequestError::Preparing) => Self::Preparing,
            error => Self::Other(error.to_string()),
        }
    }
}

impl From<ServiceError> for Problem {
    fn from(error: ServiceError) -> Self {
        match error {
            ServiceError::Failed { .. } => Self::StartFailed,
            ServiceError::NotReady
            | ServiceError::Unreachable
            | ServiceError::Client(
                ClientError::Disconnected | ClientError::Connect(ConnectError::NotRunning | ConnectError::Busy),
            ) => Self::NotReached(error.to_string()),
            error => Self::Other(error.to_string()),
        }
    }
}

/// The other side of [`Clients`]. Ends once its input does, and leaves no service behind.
pub fn run(seed: u64) {
    let service = Service::find().unwrap();
    let voice = Voice::default();
    thread::scope(|scope| {
        let (service, voice) = (&service, &voice);
        let askers: Vec<_> = (0..ASKERS)
            .map(|number| {
                let random = Random::new(seed.wrapping_mul(ASKERS as u64).wrapping_add(number as u64));
                let asker = Asker {
                    voice,
                    number,
                    random,
                    sessions: Vec::new(),
                };
                scope.spawn(move || asker.run(service))
            })
            .collect();
        let told = [
            scope.spawn(|| listen_for_changes(service, voice)),
            scope.spawn(|| follow_running_sessions(service, voice)),
        ];
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        voice.is_over.store(true, SeqCst);
        // Before the service is stopped, because that would also end the wait for an answer that never comes.
        for asker in askers {
            asker.join().unwrap();
        }
        // Nothing else ends the waits for the next change, and a client may just have started another service.
        while !told.iter().all(ScopedJoinHandle::is_finished) {
            let _ = voice.stop(service);
            thread::sleep(TIME_AFTER_A_FAILURE);
        }
    });
    voice.stop(&service).unwrap();
}

#[derive(Default)]
struct Voice {
    is_over: AtomicBool,
    output: Mutex<()>,
}

impl Voice {
    fn is_over(&self) -> bool {
        self.is_over.load(SeqCst)
    }

    fn say(&self, said: &Said) {
        let _output = self.output.lock().unwrap();
        // Nobody listens any more if the test was cut short.
        let _ = Frame::new(said).unwrap().write(&mut io::stdout().lock());
    }

    fn stop(&self, service: &Service) -> Result<(), ServiceError> {
        if service.stop()? {
            self.say(&Said::Stopped);
        }
        Ok(())
    }

    /// Also returns when the call began that led to the connection, or `None` once it is over.
    fn connect(&self, service: &Service) -> Option<(Client, Timestamp)> {
        while !self.is_over() {
            let (connected, call) = timed("connect", || service.connect());
            match connected {
                Ok(client) => {
                    let began = call.began;
                    self.say(&Said::Connected(call));
                    return Some((client, began));
                }
                Err(error) => {
                    self.say(&Said::Failed {
                        last_success: call.began,
                        call,
                        problem: error.into(),
                    });
                    thread::sleep(TIME_AFTER_A_FAILURE);
                }
            }
        }
        None
    }
}

fn timed<T>(what: &str, call: impl FnOnce() -> T) -> (T, Call) {
    let began = now();
    let result = call();
    let ended = now();
    let what = what.to_owned();
    (result, Call { what, began, ended })
}

fn listen_for_changes(service: &Service, voice: &Voice) {
    while let Some((client, mut last_success)) = voice.connect(service) {
        let error = loop {
            let ask = || {
                let changes = client.subscribe_to_changes()?;
                changes.next()?;
                let told = changes.next()?;
                Ok::<_, ClientError>(told)
            };
            let began = now();
            let told = match ask() {
                Ok(told) => told,
                Err(error) => break (began, error),
            };
            last_success = began;
            let request = ReportRequest {
                filter: Filter::new(TIME_ZONE, DateRange::default()),
                by: Dimension::Model,
            };
            let (found, call) = timed("report after a change", || client.report(request, None)?.wait());
            let called_at = call.began;
            match found {
                Ok(found) if found.freshness.changed_at >= told.changed_at => voice.say(&Said::ToldOfChange),
                Ok(_) => voice.say(&Said::Failed {
                    call,
                    last_success,
                    problem: Problem::Other("an answer was older than the change that was told of".to_owned()),
                }),
                Err(error) => break (call.began, error),
            }
            last_success = called_at;
        };
        let (began, error) = error;
        voice.say(&Said::Failed {
            call: Call {
                what: "changes".to_owned(),
                began,
                ended: now(),
            },
            last_success,
            problem: error.into(),
        });
    }
}

fn follow_running_sessions(service: &Service, voice: &Voice) {
    while let Some((client, connected_at)) = voice.connect(service) {
        let subscribed_at = now();
        let (first, mut call) = timed("live", || {
            let live = client.subscribe_to_live()?;
            let update = live.next()?;
            Ok::<_, ClientError>((live, update))
        });
        let (error, last_success) = match first {
            Ok((live, mut update)) => {
                let mut is_first = true;
                let error = loop {
                    voice.say(&Said::ToldOfRunning(ToldOfRunning {
                        subscribed_at,
                        is_first,
                        update,
                    }));
                    is_first = false;
                    call.began = now();
                    update = match live.next() {
                        Ok(update) => update,
                        Err(error) => break error,
                    };
                };
                // An update can have come long before it is looked at, so it doesn't tell that the service still ran.
                (error, subscribed_at)
            }
            Err(error) => (error, connected_at),
        };
        call.ended = now();
        voice.say(&Said::Failed {
            call,
            last_success,
            problem: error.into(),
        });
    }
}

type Outcome = Result<(Freshness, Answer), ClientError>;

struct Asker<'a> {
    voice: &'a Voice,
    number: usize,
    random: Random,
    /// Some that the service has told of.
    sessions: Vec<String>,
}

impl Asker<'_> {
    fn run(mut self, service: &Service) {
        while let Some((client, mut last_success)) = self.voice.connect(service) {
            while !self.voice.is_over() && self.ask(&client, &mut last_success) {
                thread::sleep(MOST_TIME_BETWEEN_REQUESTS.mul_f64(self.random.fraction()));
            }
        }
    }

    /// Returns whether the connection is still there.
    fn ask(&mut self, client: &Client, last_success: &mut Timestamp) -> bool {
        let is_replaced = self.random.below(8) == 0;
        let requests: Vec<_> = (0..=u32::from(is_replaced)).map(|_| self.next_request()).collect();
        let voice = self.voice;
        let (outcomes, call) = timed("ask", || {
            let begun: Vec<_> = requests
                .iter()
                .map(|request| begin(client, request.clone(), is_replaced.then_some(SLOT)))
                .collect();
            let outcomes = begun.into_iter().map(|begun| begun.and_then(|wait| wait()));
            outcomes.collect::<Vec<Outcome>>()
        });
        let mut is_connected = true;
        let last = requests.len() - 1;
        for (number, (request, outcome)) in requests.into_iter().zip(outcomes).enumerate() {
            let call = Call {
                what: name_of(&request).to_owned(),
                ..call.clone()
            };
            match outcome {
                Ok((freshness, answer)) => {
                    self.remember_sessions(&answer);
                    voice.say(&Said::Answered(Box::new(Answered {
                        asker: self.number,
                        call,
                        request,
                        answer,
                        freshness,
                    })));
                }
                Err(error) => {
                    let problem = match error {
                        ClientError::Refused(RequestError::Superseded) if number < last => Problem::Superseded,
                        error => error.into(),
                    };
                    is_connected &= matches!(
                        problem,
                        Problem::Superseded | Problem::UnknownSession | Problem::Preparing
                    );
                    voice.say(&Said::Failed {
                        call,
                        last_success: *last_success,
                        problem,
                    });
                }
            }
        }
        if is_connected {
            *last_success = call.began;
        }
        is_connected
    }

    fn remember_sessions(&mut self, answer: &Answer) {
        if let Answer::Sessions(page) = answer {
            self.sessions.extend(page.rows.iter().map(|row| row.session.id.clone()));
            let surplus = self.sessions.len().saturating_sub(100);
            self.sessions.drain(..surplus);
        }
    }

    fn filter(&mut self) -> Filter {
        let everything = Filter::new(TIME_ZONE, DateRange::default());
        match self.random.below(8) {
            0 => Filter {
                models: vec![Some("claude-alder-9".to_owned())],
                ..everything
            },
            1 => {
                let day = Some(DAY.parse().unwrap());
                Filter::new(TIME_ZONE, DateRange { first: day, last: day })
            }
            _ => everything,
        }
    }

    fn next_request(&mut self) -> Request {
        const REPORTS: &[Dimension] = &[
            Dimension::Day,
            Dimension::Project,
            Dimension::Branch,
            Dimension::Model,
            Dimension::Tool,
            Dimension::Skill,
            Dimension::Subagent,
        ];
        let filter = self.filter();
        match self.random.below(14) {
            0 => Request::Status,
            1 | 2 => Request::Overview(OverviewRequest {
                filter,
                stack_by: self.random.one_of(&[StackBy::Model, StackBy::Project]),
                now: NOW,
            }),
            3 | 4 => Request::Report(ReportRequest {
                filter,
                by: self.random.one_of(REPORTS),
            }),
            5 | 6 if !self.sessions.is_empty() => {
                let known = self.random.below(self.sessions.len() as u64) as usize;
                let is_unknown = self.random.below(8) == 0;
                Request::Session(SessionRequest {
                    id: if is_unknown {
                        UNKNOWN_SESSION.to_owned()
                    } else {
                        self.sessions[known].clone()
                    },
                    agent_type: None,
                    sync: self.random.below(2) == 0,
                })
            }
            7 => Request::Tool(ToolRequest {
                filter,
                name: "Bash".to_owned(),
                descriptor: DescriptorChoice::Any,
                descriptors_by: DescriptorOrder::Calls,
                calls: self
                    .random
                    .one_of(&[CallList::Slowest, CallList::Failed, CallList::LargestResults]),
            }),
            8 => Request::Efficiency(EfficiencyRequest { filter }),
            9 => Request::Prices(PricesRequest { now: NOW }),
            10 => Request::Projects,
            11 => Request::FindSessions(FindSessionsRequest {
                text: self.random.one_of(&["", "a", "no title has this"]).to_owned(),
                limit: 20,
            }),
            12 => Request::FilterOptions,
            _ => Request::Sessions(SessionsRequest {
                filter,
                sort_by: self.random.one_of(SessionColumn::ALL),
                direction: self.random.one_of(&[Direction::Ascending, Direction::Descending]),
                offset: self.random.below(3) as u32 * 20,
                limit: 20,
                with_totals: self.random.one_of(&[false, true]),
            }),
        }
    }
}

fn name_of(request: &Request) -> &'static str {
    match request {
        Request::Status => "status",
        Request::Overview(_) => "overview",
        Request::Report(_) => "report",
        Request::Sessions(_) => "sessions",
        Request::Session(request) if request.id == UNKNOWN_SESSION => UNKNOWN_SESSION_NAME,
        Request::Session(_) => "session",
        Request::Tool(_) => "tool",
        Request::Efficiency(_) => "efficiency",
        Request::SubscribeToChanges => "changes",
        Request::SubscribeToLive => "live",
        Request::Reindex(_) => "reindex",
        Request::Prices(_) => "prices",
        Request::Projects => "projects",
        Request::FindSessions(_) => "find_sessions",
        Request::FilterOptions => "filter_options",
        Request::UpdatePrices => "update_prices",
        Request::Stop => "stop",
    }
}

fn begin(client: &Client, request: Request, slot: Option<&str>) -> Result<Box<dyn FnOnce() -> Outcome>, ClientError> {
    macro_rules! waiting {
        ($pending:expr, $answer:expr) => {{
            let pending = $pending?;
            Box::new(move || {
                let fresh = pending.wait()?;
                Ok((fresh.freshness, $answer(fresh.value)))
            })
        }};
    }
    Ok(match request {
        Request::Status => waiting!(client.status(), |status| Answer::Status(Box::new(status))),
        Request::Overview(request) => {
            waiting!(client.overview(request, slot), |overview| Answer::Overview(Box::new(
                overview
            )))
        }
        Request::Report(request) => waiting!(client.report(request, slot), Answer::Report),
        Request::Sessions(request) => waiting!(client.sessions(request, slot), Answer::Sessions),
        Request::Session(request) => {
            waiting!(client.session(request, slot), |session| Answer::Session(Box::new(
                session
            )))
        }
        Request::Tool(request) => waiting!(client.tool(request, slot), |tool| Answer::Tool(Box::new(tool))),
        Request::Efficiency(request) => waiting!(client.efficiency(request, slot), Answer::Efficiency),
        Request::Prices(request) => waiting!(client.prices(request, slot), Answer::Prices),
        Request::Projects => waiting!(client.projects(slot), Answer::Projects),
        Request::FilterOptions => waiting!(client.filter_options(slot), Answer::FilterOptions),
        Request::FindSessions(request) => waiting!(client.find_sessions(request, slot), Answer::FoundSessions),
        Request::SubscribeToChanges
        | Request::SubscribeToLive
        | Request::Reindex(_)
        | Request::UpdatePrices
        | Request::Stop => unreachable!("nobody asks for it like that"),
    })
}

/// A process with several clients in it, which ask until this is dropped.
pub struct Clients {
    process: Child,
    input: Option<ChildStdin>,
    said: Receiver<Said>,
}

impl Clients {
    pub fn start(mut program: Command, seed: u64) -> Self {
        // Neither Ctrl+C nor the end of the terminal may reach it, so that it can still stop the service.
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(
            &mut program,
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        );
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut program, 0);
        let mut process = program
            .args([MODE, &seed.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = process.stdout.take().unwrap();
        let (sender, said) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(Some(said)) = frame::read(&mut output) {
                if sender.send(said).is_err() {
                    return;
                }
            }
        });
        Self {
            input: process.stdin.take(),
            process,
            said,
        }
    }

    pub fn said_so_far(&self) -> impl Iterator<Item = Said> {
        self.said.try_iter()
    }

    /// Has them stop the service and end. One that never gets an answer keeps them from it. Returns what they still said,
    /// and whether they ended.
    pub fn finish(mut self) -> (Vec<Said>, bool) {
        self.input = None;
        let mut last_words = Vec::new();
        loop {
            match self.said.recv_timeout(PATIENCE) {
                Ok(said) => last_words.push(said),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => return (last_words, false),
            }
        }
        assert!(self.process.wait().unwrap().success());
        (last_words, true)
    }
}

impl Drop for Clients {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}
