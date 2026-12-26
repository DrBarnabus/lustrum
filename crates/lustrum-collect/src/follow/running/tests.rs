use std::process::{Child, Command, Stdio};

use notify::{
    EventKind,
    event::{CreateKind, DataChange, ModifyKind, RemoveKind},
};

use super::*;
use crate::{
    claude_code::{collector_tests::Home, tests::fixtures::*},
    follow::tests::{LIMIT, NEVER, source},
};

const SHORT: Duration = Duration::from_millis(20);

/// Nothing is noticed by looking from time to time, unless a process is running.
fn watching() -> Options {
    Options {
        intervals: Intervals {
            gathering: SHORT,
            sweep_when_watching: NEVER,
            poll: SHORT,
            shortest_pause: SHORT,
            longest_pause: SHORT,
            ..Intervals::default()
        },
        ..Options::default()
    }
}

struct Followed {
    follower: Option<RunningFollower>,
    told: Receiver<Vec<RunningSession>>,
}

impl Followed {
    fn start(home: &Home, mode: SourceMode, options: Options) -> Self {
        let (sender, told) = mpsc::channel();
        let tell = move |running| {
            let _ = sender.send(running);
        };
        Self {
            follower: Some(RunningFollower::start_with(options, &source(home, mode), tell).unwrap()),
            told,
        }
    }

    #[track_caller]
    fn next(&self) -> Vec<RunningSession> {
        self.told.recv_timeout(LIMIT).expect("it should have been told")
    }
}

/// A process of the test's own that does nothing until it is killed.
struct Agent(Child);

impl Agent {
    fn start() -> Self {
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "follow::running::tests::wait_for_the_end_of_the_input",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn();
        Self(child.unwrap())
    }

    fn kill(&mut self) {
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "only a process for other tests to start"]
fn wait_for_the_end_of_the_input() {
    io::copy(&mut io::stdin(), &mut io::sink()).unwrap();
}

/// Written on another machine.
fn elsewhere(process: u32) -> OpenSession<'static> {
    OpenSession {
        process,
        session: SESSION,
        status: "busy",
        started_at: 0,
        domain: "plan9:orchard",
    }
}

fn here(agent: &Agent) -> OpenSession<'static> {
    OpenSession {
        process: agent.0.id(),
        started_at: Now::read().date,
        ..elsewhere(0)
    }
}

/// It doesn't say which machine it is from, so that this one is assumed.
fn open(home: &Home, file: &OpenSession<'_>) {
    home.write(&file.path(), file.json().replace("plan9:orchard", ""));
}

#[test]
fn sessions_are_noticed_as_they_open_and_close_in_a_source_that_never_had_any() {
    for mode in [SourceMode::Watch, SourceMode::Poll] {
        let home = Home::new();
        let followed = Followed::start(&home, mode, watching());
        for _ in 0..2 {
            home.write(&elsewhere(1).path(), elsewhere(1).json());
            assert_eq!(followed.next().len(), 1, "{mode:?}");
            home.remove(&elsewhere(1).path());
            assert_eq!(followed.next(), [], "{mode:?}");
            home.remove("sessions");
        }
    }
}

#[test]
fn a_process_that_ends_without_tidying_up_is_noticed() {
    let home = Home::new();
    let mut agent = Agent::start();
    let file = here(&agent);
    open(&home, &file);
    let followed = Followed::start(&home, SourceMode::Watch, watching());
    assert_eq!(followed.next()[0].sign_of_life, SignOfLife::Process);

    agent.kill();

    assert_eq!(followed.next(), []);
    assert!(home.path(&file.path()).exists());
}

#[test]
fn a_file_from_before_its_process_was_replaced_by_another_is_no_open_session() {
    let home = Home::new();
    let agent = Agent::start();
    let long_ago = OpenSession {
        started_at: Now::read().date - 60 * 60 * 1000,
        ..here(&agent)
    };
    open(&home, &long_ago);
    home.touch(&long_ago.path(), 1);
    let followed = Followed::start(&home, SourceMode::Watch, watching());

    home.write(&elsewhere(1).path(), elsewhere(1).json());

    assert_eq!(followed.next().len(), 1);
}

#[test]
fn a_change_is_told_once_and_nothing_after_the_end() {
    let home = Home::new();
    let agent = Agent::start();
    open(&home, &here(&agent));
    let mut followed = Followed::start(&home, SourceMode::Watch, watching());
    let first = followed.next();

    assert!(followed.told.recv_timeout(SHORT * 10).is_err());
    let idle = OpenSession {
        status: "idle",
        ..here(&agent)
    };
    open(&home, &idle);
    assert_ne!(followed.next()[0].state, first[0].state);

    followed.follower = None;
    home.remove(&idle.path());
    assert_eq!(followed.told.recv_timeout(LIMIT), Err(RecvTimeoutError::Disconnected));
}

#[test]
fn a_source_that_goes_has_no_open_sessions_until_it_is_back() {
    let home = Home::new();
    let agent = Agent::start();
    open(&home, &here(&agent));
    let followed = Followed::start(&home, SourceMode::Poll, watching());
    assert_eq!(followed.next().len(), 1);

    std::fs::rename(home.root(), home.root().with_extension("away")).unwrap();
    assert_eq!(followed.next(), []);
    std::fs::rename(home.root().with_extension("away"), home.root()).unwrap();
    assert_eq!(followed.next().len(), 1);
}

#[test]
fn a_watcher_that_misses_a_change_is_not_relied_on_again() {
    let home = Home::new();
    let options = Options {
        intervals: Intervals {
            sweep_when_watching: SHORT,
            ..watching().intervals
        },
        start_watcher: Box::new(|_, _| Ok(Box::new(()))),
    };
    let followed = Followed::start(&home, SourceMode::Watch, options);
    home.write(&elsewhere(1).path(), elsewhere(1).json());
    assert_eq!(followed.next().len(), 1);
    drop(followed);

    let has_heard = |written_at: Timestamp| {
        let (signals, received) = mpsc::channel();
        let worker = Worker {
            files: SessionFiles::new(&home.source()),
            mode: SourceMode::Watch,
            intervals: Intervals::default(),
            start_watcher: Box::new(watch_folder),
            tell: Arc::default(),
            told: Vec::new(),
            signals,
            received,
            has_missed_change: false,
            doubt: Doubt::default(),
            pause: SHORT,
        };
        !worker.should_have_heard(&[written_at])
    };
    let now = Now::read().date;
    assert!(has_heard(now) && has_heard(now - 5_000));
    assert!(!has_heard(now - 11_000));
}

#[test]
fn a_watcher_has_some_time_to_tell_of_what_was_found_without_it() {
    let start = Instant::now();
    let limit = Duration::from_secs(10);
    let mut doubt = Doubt::default();
    let mut is_certain = |was_notified, is_late, seconds| {
        doubt.is_certain(was_notified, is_late, start + Duration::from_secs(seconds), limit)
    };

    assert!(!is_certain(false, false, 0));
    assert!(!is_certain(false, true, 1));
    assert!(!is_certain(false, false, 10));
    assert!(!is_certain(true, true, 11), "it told of it after all");
    assert!(!is_certain(false, false, 60));
    assert!(!is_certain(false, true, 61));
    assert!(!is_certain(false, true, 70));
    assert!(is_certain(false, false, 71));
}

#[test]
fn a_notification_counts_if_it_can_concern_an_open_session() {
    let root = Path::new("home").join(".claude");
    let folder = root.join("sessions");
    let changed = EventKind::Modify(ModifyKind::Data(DataChange::Any));
    let created = EventKind::Create(CreateKind::Any);
    let removed = EventKind::Remove(RemoveKind::Any);
    for (kind, path, expected) in [
        (changed, folder.join("4711.json"), Some(Signal::Changed)),
        (created, folder.join("4711.json"), Some(Signal::Changed)),
        (removed, folder.join("4711.json"), Some(Signal::Changed)),
        (changed, folder.join("4711.key"), None),
        (changed, folder.clone(), None),
        (created, folder.clone(), Some(Signal::Outdated)),
        (removed, root.clone(), Some(Signal::Outdated)),
        (created, root.join("history.jsonl"), None),
    ] {
        let event = Event::new(kind).add_path(path.clone());
        assert_eq!(signal_of(&folder, Ok(event)), expected, "{kind:?} {}", path.display());
    }
    let both = Event::new(removed)
        .add_path(folder.join("1.json"))
        .add_path(folder.clone());
    assert_eq!(signal_of(&folder, Ok(both)), Some(Signal::Outdated));
    let lost = Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
    assert_eq!(signal_of(&folder, Ok(lost)), Some(Signal::Changed));
    assert_eq!(
        signal_of(&folder, Err(notify::Error::generic("lost"))),
        Some(Signal::Failed)
    );
}
