//! The real service over made-up sources, for what only it can tell: which sessions run, and what they do.
//!
//! It runs in this process, so it has no analytics worker. What the Overview asks of that is answered from a copy of the
//! database.

use std::{
    env, fs,
    io::{BufRead, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use async_channel::Sender;
use futures_lite::{StreamExt, future, stream};
use jiff::{Timestamp, tz::TimeZone};
use lustrum_app::data::{Answering, Link, Surroundings, Told};
use lustrum_daemon::{Claim, Config, Daemon, Environment, Inbox, Limits, Stopper};
use lustrum_model::{FindSessionsRequest, LiveUpdate, OverviewRequest, Project};
use lustrum_protocol::{Answer, Client, ClientError, Fresh, Freshness, Home, Request};
use lustrum_query::Replica;
use lustrum_store::ReadOnlyStore;
use tempfile::TempDir;

/// For whatever the service has to notice.
pub const PATIENCE: Duration = Duration::from_secs(60);
pub const ZONE: &str = "Europe/London";

/// A dollar for a million tokens of any kind, so that a cost can be told from the tokens.
const PRICES: &str = r#"
[prices.models."claude-alder-9"]
input = 1.0
output = 1.0
cache_read = 1.0
cache_write_5m = 1.0
cache_write_1h = 1.0
web_search = 0.0
"#;

pub struct Service {
    stopper: Stopper,
    daemon: Option<JoinHandle<()>>,
    link: Arc<Forwarded>,
    processes: Vec<Child>,
    // Released last, once the databases are closed.
    folder: TempDir,
}

type Passing<T> = Vec<(Told<T>, Sender<Result<T, ClientError>>)>;

struct Forwarded {
    client: Client,
    database: PathBuf,
    copy: PathBuf,
    replica: Mutex<Option<Replica>>,
    live: Mutex<Passing<LiveUpdate>>,
    changes: Mutex<Passing<Freshness>>,
}

impl Service {
    pub fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("home");
        let source = folder.path().join("claude");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(source.join("sessions")).unwrap();
        let config = format!("[[source]]\nname = 'made-up'\npath = '{}'\n{PRICES}", source.display());
        fs::write(home.join("config.toml"), config).unwrap();

        let environment = Environment {
            home: Home {
                lustrum: Some(home),
                user: None,
            },
            xdg_config_home: None,
            xdg_data_home: None,
            claude_config_dir: Some(source),
        };
        let claim = Claim::take(&environment).unwrap();
        let folders = &claim.folders;
        let config = Config::read(&folders.config_file(), &folders.default_source).unwrap();
        let database = folders.data.database();
        let state = environment.home.state_folder().unwrap();

        let inbox = Inbox::default();
        let stopper = inbox.stopper();
        let no_worker = folder.path().join("no-worker");
        let mut daemon = Daemon::start(claim, no_worker, Limits::default()).unwrap();
        daemon.listen(&config, &inbox).unwrap();
        let collecting = thread::spawn(move || daemon.collect(&config, inbox).unwrap());

        let client = Client::connect(&state).unwrap();
        let status = client.status().unwrap().wait().unwrap().value;
        let sources: Vec<_> = status.sources.iter().map(|source| source.name.as_str()).collect();
        assert_eq!(sources, ["made-up"]);
        let link = Arc::new(Forwarded {
            client,
            database,
            copy: folder.path().join("copy.duckdb"),
            replica: Mutex::default(),
            live: Mutex::default(),
            changes: Mutex::default(),
        });
        Self {
            stopper,
            daemon: Some(collecting),
            link,
            processes: Vec::new(),
            folder,
        }
    }

    /// The folder of the only source.
    pub fn source(&self) -> PathBuf {
        self.folder.path().join("claude")
    }

    /// Adds lines to a file of the source.
    pub fn write(&self, path: &str, lines: &[String]) {
        let path = self.source().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::OpenOptions::new().append(true).create(true).open(path).unwrap();
        file.write_all((lines.join("\n") + "\n").as_bytes()).unwrap();
    }

    /// Starts a process that stands for one of Claude Code, and returns its ID.
    pub fn start_process(&mut self) -> u32 {
        let child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "service::stands_by", "--ignored"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let id = child.id();
        self.processes.push(child);
        id
    }

    pub fn stop_process(&mut self, id: u32) {
        let at = self.processes.iter().position(|child| child.id() == id).unwrap();
        let mut child = self.processes.swap_remove(at);
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// The projects of the sessions, as far as they are stored.
    pub fn projects(&self) -> Vec<Project> {
        let pending = self.link.client.projects(None).unwrap();
        pending.wait().unwrap().value
    }

    /// Waits until the service has stored a session with each of these titles.
    pub fn wait_for(&self, titles: &[&str]) {
        let until = Instant::now() + PATIENCE;
        loop {
            let mut store = ReadOnlyStore::open(&self.link.database).unwrap();
            let snapshot = store.snapshot().unwrap();
            let all = FindSessionsRequest {
                text: String::new(),
                limit: 100,
            };
            let found = snapshot.find_sessions(&all).unwrap();
            let is_there = |title: &&str| found.iter().any(|session| session.title.as_deref() == Some(*title));
            if titles.iter().all(is_there) {
                return;
            }
            assert!(Instant::now() < until, "the service only stored {found:#?}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Passes on what the service has told the app since last time.
    pub fn pass_on(&self) {
        pass_on(&self.link.live);
        pass_on(&self.link.changes);
    }

    pub fn surroundings(&self) -> Surroundings {
        let link = Arc::clone(&self.link);
        let zone = TimeZone::get(ZONE).unwrap();
        Surroundings {
            version: "0.2.0",
            connector: Arc::new(move || {
                let link: Arc<dyn Link> = link.clone();
                Box::pin(std::future::ready(Ok(link)))
            }),
            clock: Arc::new(move || Timestamp::now().to_zoned_datetime(zone.clone())),
            instant: Arc::new(Timestamp::now),
            state_folder: Arc::new(|| None),
            send_out: |_, _| {},
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        for child in &mut self.processes {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.stopper.stop();
        if let Some(Err(reason)) = self.daemon.take().map(JoinHandle::join) {
            let reason = reason.downcast_ref::<String>().map(String::as_str);
            let reason = reason.unwrap_or("a panic without words");
            eprintln!("The service panicked: {reason}");
            assert!(thread::panicking(), "the service panicked: {reason}");
        }
    }
}

/// What the processes of [`Service::start_process`] run, which ends with their input.
#[test]
#[ignore = "only started by the tests of running sessions"]
fn stands_by() {
    let mut line = String::new();
    while std::io::stdin().lock().read_line(&mut line).unwrap() > 0 {}
}

/// The test platform takes it amiss if another thread than its own wakes a task, so the streams are only looked at.
fn pass_on<T>(streams: &Mutex<Passing<T>>) {
    for (told, sender) in streams.lock().unwrap().iter_mut() {
        while let Some(Some(item)) = future::block_on(future::poll_once(told.next())) {
            let _ = sender.try_send(item);
        }
    }
}

fn passed_on<T: Send + 'static>(streams: &Mutex<Passing<T>>, told: Told<T>) -> Told<T> {
    let (sender, receiver) = async_channel::unbounded();
    streams.lock().unwrap().push((told, sender));
    stream::unfold(receiver, |receiver| async move {
        Some((receiver.recv().await.ok()?, receiver))
    })
    .boxed()
}

impl Link for Forwarded {
    fn program_version(&self) -> String {
        self.client.service().program_version.clone()
    }

    fn ask(&self, request: Request, slot: &str) -> Answering {
        let answer = match request {
            Request::Overview(request) => Ok(Fresh {
                freshness: Freshness {
                    changed_at: None,
                    is_importing: false,
                },
                value: self.overview(&request),
            }),
            Request::Status | Request::Session(_) | Request::Projects | Request::FilterOptions => {
                self.client.ask(request, Some(slot)).and_then(|pending| pending.wait())
            }
            // Such as the one that only wakes the analytics.
            _ => return Box::pin(std::future::pending()),
        };
        Box::pin(std::future::ready(answer))
    }

    fn changes(&self) -> Told<Freshness> {
        passed_on(&self.changes, Link::changes(&self.client))
    }

    fn live(&self) -> Told<LiveUpdate> {
        passed_on(&self.live, Link::live(&self.client))
    }
}

impl Forwarded {
    fn overview(&self, request: &OverviewRequest) -> Answer {
        let mut replica = self.replica.lock().unwrap();
        // Never brought up to date, so of the answer only what it says of running sessions can be relied on.
        let replica = replica.get_or_insert_with(|| {
            let mut store = ReadOnlyStore::open(&self.database).unwrap();
            Replica::open(self.copy.clone(), &mut store).unwrap().replica
        });
        Answer::Overview(Box::new(replica.overview(request).unwrap()))
    }
}
