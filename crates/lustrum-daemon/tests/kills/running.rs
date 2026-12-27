//! Processes that have made-up sessions open, as Claude Code would, and what a client that follows them is told.

use std::{
    collections::BTreeMap,
    env,
    fmt::{self, Display, Formatter},
    io,
    process::{Child, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use lustrum_model::{LivePicture, LiveSession, SessionRequest, ThreadId, Timestamp};
use lustrum_protocol::{Client, ClientError, RequestError};

use crate::{
    answers::Period,
    clients::{ToldOfRunning, now},
    fixtures::OpenSession,
    lustrumd::PATIENCE,
    platform::Process,
    random::Random,
    report::{add_all, count},
    sessions::Sessions,
    support::isolated,
};

pub const MODE: &str = "--keep-a-session-open";

/// In each folder. The first one stays for as long as the folder does.
const OPEN_SESSIONS: usize = 3;
const NEW_TURNS: u32 = 2;

/// Until it is killed, or whoever started it has gone.
pub fn keep_a_session_open() {
    let _ = io::copy(&mut io::stdin(), &mut io::sink());
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    Began,
    Ended,
    /// Its process went without tidying up.
    Crashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Lustrumd {
    Runs,
    HasGone,
}

const CHANGES: [(Change, Lustrumd, &str); 6] = [
    (Change::Began, Lustrumd::Runs, "began while lustrumd ran"),
    (Change::Ended, Lustrumd::Runs, "ended while lustrumd ran"),
    (Change::Crashed, Lustrumd::Runs, "crashed while lustrumd ran"),
    (Change::Began, Lustrumd::HasGone, "began without lustrumd"),
    (Change::Ended, Lustrumd::HasGone, "ended without lustrumd"),
    (Change::Crashed, Lustrumd::HasGone, "crashed without lustrumd"),
];

#[derive(Default)]
pub struct Tally {
    changes: BTreeMap<(Change, Lustrumd), u32>,
    first_pictures: u32,
    updates: u32,
    /// How often everything that was told was right.
    right_pictures: u32,
    sessions_compared: u32,
    full_feeds: u32,
    longest_until_right: Duration,
}

impl Tally {
    pub fn add(&mut self, more: Self) {
        add_all(&mut self.changes, more.changes);
        self.first_pictures += more.first_pictures;
        self.updates += more.updates;
        self.right_pictures += more.right_pictures;
        self.sessions_compared += more.sessions_compared;
        self.full_feeds += more.full_feeds;
        self.longest_until_right = self.longest_until_right.max(more.longest_until_right);
    }

    pub fn has_everything(&self) -> bool {
        self.changes.len() == CHANGES.len()
            && [
                self.updates,
                self.right_pictures,
                self.sessions_compared,
                self.full_feeds,
            ]
            .iter()
            .all(|times| *times > 0)
    }
}

impl Display for Tally {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        writeln!(formatter, "running sessions that")?;
        for (change, lustrumd, name) in CHANGES {
            let times = self.changes.get(&(change, lustrumd)).copied().unwrap_or(0);
            writeln!(formatter, "  {name:<38} {times:>6}")?;
        }
        write!(
            formatter,
            "a client was told of all of them {} times, and of changes {} times. {} times it had them right, after {:.1?} \
             at most, with what is stored about {} sessions and {} full feeds",
            self.first_pictures,
            self.updates,
            self.right_pictures,
            self.longest_until_right,
            self.sessions_compared,
            self.full_feeds
        )
    }
}

struct Agent {
    /// Its ID isn't given to another process while this exists and hasn't been waited for.
    process: Child,
    folder: usize,
    session: String,
    started_at: Timestamp,
    /// If no `lustrumd` was running then, when the last one was killed.
    ended_at: Option<Timestamp>,
}

impl Agent {
    fn start(folder: usize, session: String) -> Self {
        let process = isolated(env::current_exe().unwrap())
            .arg(MODE)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Self {
            process,
            folder,
            session,
            started_at: now(),
            ended_at: None,
        }
    }

    fn file(&self) -> OpenSession<'_> {
        OpenSession {
            process: self.process.id(),
            session: &self.session,
            status: "busy",
            started_at: self.started_at,
            // Then this machine is assumed.
            domain: "",
        }
    }

    fn end(&mut self, lustrumd_gone_since: Option<Timestamp>) {
        let process = Process::open(self.process.id()).unwrap();
        assert!(process.kill(), "a made-up session ended by itself");
        assert!(process.has_gone_within(PATIENCE));
        self.ended_at = lustrumd_gone_since.or_else(|| Some(now()));
    }

    fn is_running(&self) -> bool {
        self.ended_at.is_none()
    }

    fn can_be_known_to(&self, client: &ToldOfRunning, ends: &[Period]) -> bool {
        let is_between = |ended_at| {
            let mut ends = ends.iter();
            ends.any(|(began, ended)| ended_at <= *began && *ended < client.subscribed_at)
        };
        !self.ended_at.is_some_and(is_between)
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// What the client that follows the running sessions knows.
struct Known {
    subscribed_at: Timestamp,
    picture: LivePicture,
}

pub struct Running {
    agents: Vec<Agent>,
    known: Option<Known>,
    random: Random,
    pub tally: Tally,
}

impl Running {
    pub fn new(folders: &mut [Sessions], random: Random) -> Self {
        let mut running = Self {
            agents: Vec::new(),
            known: None,
            random,
            tally: Tally::default(),
        };
        for (number, sessions) in folders.iter_mut().enumerate() {
            running.begin(number, sessions, sessions.first());
            for _ in 1..OPEN_SESSIONS {
                running.begin_any(number, sessions);
            }
        }
        running
    }

    fn begin(&mut self, folder: usize, sessions: &Sessions, session: String) {
        let agent = Agent::start(folder, session);
        sessions.claude.write(&agent.file().path(), agent.file().json());
        self.agents.push(agent);
    }

    fn begin_any(&mut self, folder: usize, sessions: &mut Sessions) {
        let session = loop {
            let session = sessions.any();
            if !self
                .agents
                .iter()
                .any(|agent| agent.is_running() && agent.session == session)
            {
                break session;
            }
        };
        self.begin(folder, sessions, session);
    }

    /// Ends one session in order and one without, and begins as many. Only in folders that are collected from.
    pub fn change(&mut self, folders: &mut [Sessions], followed: &[usize], lustrumd_gone_since: Option<Timestamp>) {
        let lustrumd = match lustrumd_gone_since {
            Some(_) => Lustrumd::HasGone,
            None => Lustrumd::Runs,
        };
        for change in [Change::Ended, Change::Crashed] {
            let can_end = |agent: &Agent| {
                let sessions = &folders[agent.folder];
                agent.is_running() && followed.contains(&agent.folder) && agent.session != sessions.first()
            };
            let agents = self.agents.iter().enumerate();
            let choices: Vec<_> = agents
                .filter(|(_, agent)| can_end(agent))
                .map(|(number, _)| number)
                .collect();
            let agent = &mut self.agents[self.random.one_of(&choices)];
            let (folder, file) = (agent.folder, agent.file().path());
            agent.end(lustrumd_gone_since);
            if change == Change::Ended {
                folders[folder].claude.remove(&file);
            }
            count(&mut self.tally.changes, (change, lustrumd));
            self.begin_any(folder, &mut folders[folder]);
            count(&mut self.tally.changes, (Change::Began, lustrumd));
        }
    }

    pub fn go_on(&self, folders: &mut [Sessions]) {
        for agent in self.agents.iter().filter(|agent| agent.is_running()) {
            folders[agent.folder].go_on(&agent.session, NEW_TURNS);
        }
    }

    /// `ends` are the periods in which a `lustrumd` was killed or stopped. Whatever ended before one of them can't be
    /// told of by the next `lustrumd`.
    pub fn hear(&mut self, told: Vec<ToldOfRunning>, ends: &[Period]) {
        for told in told {
            for update in &told.update.sessions {
                let id = &update.summary.session.id;
                let mut agents = self.agents.iter().filter(|agent| agent.session == *id);
                assert!(
                    agents.any(|agent| agent.can_be_known_to(&told, ends)),
                    "{id} is shown as running, but had ended before lustrumd started: {told:?}"
                );
            }
            if told.is_first {
                self.tally.first_pictures += 1;
                self.known = None;
            } else {
                self.tally.updates += 1;
            }
            let known = self.known.get_or_insert_with(|| Known {
                subscribed_at: told.subscribed_at,
                picture: LivePicture::default(),
            });
            known.picture.apply(told.update);
        }
    }

    /// Whether the client that follows them has been told, since the last `lustrumd` ended, of exactly those that run, and
    /// about each what is stored. `source_of` is the name of what a folder is collected as.
    ///
    /// `client` is only told of them after that, because every new subscription makes `lustrumd` look at them again.
    pub fn compare(
        &mut self,
        client: &Client,
        last_end: Timestamp,
        source_of: impl Fn(usize) -> Option<&'static str>,
    ) -> Result<(), String> {
        let known = self.known.as_ref().filter(|known| known.subscribed_at > last_end);
        let picture = &known.ok_or("nobody was told of the running sessions")?.picture;
        let shown = || picture.sessions.values().map(|shown| &shown.summary);
        let told: BTreeMap<_, _> = shown()
            .map(|session| (session.session.id.clone(), session.sources.clone()))
            .collect();
        let running = self.agents.iter().filter(|agent| agent.is_running());
        let expected: BTreeMap<_, _> = running
            .filter_map(|agent| Some((agent.session.clone(), vec![source_of(agent.folder)?.to_owned()])))
            .collect();
        if told != expected {
            return Err(format!("{told:?} are shown as running instead of {expected:?}"));
        }
        let mut stored_sessions = 0;
        for session in shown() {
            let expected = as_stored(client, session);
            if *session != expected {
                return Err(format!("{session:?} is shown as running instead of {expected:?}"));
            }
            stored_sessions += u32::from(session.cost.is_some());
        }
        let first = first_picture(client);
        if *picture != first {
            return Err(format!(
                "after its updates, a client has\n{picture:?}\ninstead of\n{first:?}"
            ));
        }
        let feeds = picture.sessions.values().map(|shown| shown.events.len());
        let full_feeds = feeds.filter(|events| *events == LivePicture::MOST_EVENTS).count();
        self.tally.right_pictures += 1;
        self.tally.sessions_compared += stored_sessions;
        self.tally.full_feeds += full_feeds as u32;
        Ok(())
    }

    pub fn note_wait(&mut self, wait: Duration) {
        self.tally.longest_until_right = self.tally.longest_until_right.max(wait);
    }
}

/// The same session with everything that a request for it answers as well.
fn as_stored(client: &Client, session: &LiveSession) -> LiveSession {
    let request = SessionRequest {
        id: session.session.id.clone(),
        agent_type: Some(session.session.agent_type.clone()),
        sync: false,
    };
    let answer = client.session(request, None).unwrap().wait();
    let detail = match answer {
        Ok(answer) => Some(answer.value),
        Err(ClientError::Refused(RequestError::UnknownSession | RequestError::SessionNotReadYet)) => None,
        Err(error) => panic!("no answer about {session:?}: {error}"),
    };
    let main = detail.as_ref().and_then(|detail| {
        let mut threads = detail.threads.iter();
        threads.find(|thread| thread.thread == ThreadId::Main)
    });
    let summary = detail.as_ref().map(|detail| &detail.summary);
    LiveSession {
        title: summary.and_then(|summary| summary.title.clone()),
        project: summary.and_then(|summary| summary.project.clone()),
        started_at: summary.and_then(|summary| summary.started_at),
        model: main.and_then(|main| main.model.clone()),
        cost: summary.map(|summary| summary.usage.cost),
        context_tokens: detail.as_ref().and_then(|detail| detail.context_tokens),
        ..session.clone()
    }
}

fn first_picture(client: &Client) -> LivePicture {
    let live = client.subscribe_to_live().unwrap();
    let (sender, first) = mpsc::channel();
    // Ends with the connection at the latest.
    thread::spawn(move || sender.send(live.next()));
    let mut picture = LivePicture::default();
    picture.apply(first.recv_timeout(PATIENCE).unwrap().unwrap());
    picture
}
