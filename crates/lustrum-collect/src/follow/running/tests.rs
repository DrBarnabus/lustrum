use std::{
    process::{Child, Command, Stdio},
    sync::mpsc::TryRecvError,
};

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

struct Watch {
    signals: Sender<Signal>,
    ended: Receiver<()>,
}

impl Watch {
    fn say(&self, signal: Signal) {
        self.signals.send(signal).unwrap();
    }

    fn is_kept(&self) -> bool {
        self.ended.try_recv() == Err(TryRecvError::Empty)
    }

    #[track_caller]
    fn wait_for_end(&self) {
        assert_eq!(self.ended.recv_timeout(LIMIT), Err(RecvTimeoutError::Disconnected));
    }
}

fn watched_by_test(intervals: Intervals) -> (Options, Receiver<Watch>) {
    let (sender, watches) = mpsc::channel();
    let options = Options {
        intervals,
        start_watcher: Box::new(move |_, signals| {
            let (kept, ended) = mpsc::channel::<()>();
            let _ = sender.send(Watch {
                signals: signals.clone(),
                ended,
            });
            Ok(Box::new(kept))
        }),
    };
    (options, watches)
}

fn worker(home: &Home, intervals: Intervals) -> Worker {
    let (signals, received) = mpsc::channel();
    Worker {
        files: SessionFiles::new(&home.source()),
        mode: SourceMode::Watch,
        intervals,
        start_watcher: Box::new(watch_folder),
        tell: Arc::default(),
        told: None,
        signals,
        received,
        has_missed_change: false,
        doubt: Doubt::default(),
        pause: SHORT,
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

/// Moved into place, so that no look finds it before it seems old.
fn put_from_long_ago(home: &Home, file: &OpenSession<'_>) {
    home.write("aside.json", file.json());
    home.touch("aside.json", 1);
    std::fs::create_dir_all(home.path("sessions")).unwrap();
    std::fs::rename(home.path("aside.json"), home.path(&file.path())).unwrap();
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
        assert_eq!(followed.next(), [], "{mode:?}");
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
fn a_source_without_open_sessions_says_so_once_even_if_it_is_out_of_reach() {
    for is_reachable in [true, false] {
        let home = Home::new();
        if !is_reachable {
            std::fs::rename(home.root(), home.root().with_extension("away")).unwrap();
        }
        let followed = Followed::start(&home, SourceMode::Watch, watching());

        assert_eq!(followed.next(), []);
        assert!(followed.told.recv_timeout(SHORT * 10).is_err());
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

/// Of a Linux machine. Many containers have none.
fn machine_id() -> Option<String> {
    let id = std::fs::read_to_string("/etc/machine-id").ok()?;
    Some(id.trim().to_owned()).filter(|id| !id.is_empty())
}

/// The `pidDomain` that Claude Code writes for a session of this machine.
fn domain_of_this_machine() -> String {
    if cfg!(target_os = "macos") {
        "darwin".to_owned()
    } else if cfg!(target_os = "linux") {
        let id = machine_id().unwrap_or_default();
        let namespace = std::fs::read_link("/proc/self/ns/pid").unwrap();
        format!("linux:{}:{}", id, namespace.display())
    } else {
        format!("win32:{}", sysinfo::System::host_name().unwrap().to_lowercase())
    }
}

#[test]
fn a_killed_session_of_this_machine_is_soon_gone() {
    let home = Home::new();
    let mut agent = Agent::start();
    let domain = domain_of_this_machine();
    let file = OpenSession {
        domain: &domain,
        status: "idle",
        ..here(&agent)
    };
    home.write(&file.path(), file.json());
    let mut files = SessionFiles::new(&home.source());
    let mut look = || {
        files.read().unwrap();
        files.running(false, Instant::now())
    };
    assert_eq!(look()[0].sign_of_life, SignOfLife::Process);

    agent.kill();

    // Without an ID, a Linux machine can't tell its own files from those of others.
    if cfg!(target_os = "linux") && machine_id().is_none() {
        assert!(matches!(look()[0].sign_of_life, SignOfLife::File { .. }));
    } else {
        // Windows can list a killed process for a moment longer.
        let gives_up_at = Instant::now() + LIMIT;
        while cfg!(windows) && !look().is_empty() && Instant::now() < gives_up_at {
            thread::sleep(SHORT);
        }
        assert_eq!(look(), []);
    }
}

#[test]
fn a_file_from_before_its_process_was_replaced_by_another_is_not_taken_for_that_process() {
    let home = Home::new();
    let agent = Agent::start();
    let long_ago = OpenSession {
        started_at: Now::read().date - 60 * 60 * 1000,
        ..here(&agent)
    };
    open(&home, &long_ago);
    home.touch(&long_ago.path(), 1);
    home.write(&elsewhere(1).path(), elsewhere(1).json());
    let followed = Followed::start(&home, SourceMode::Watch, watching());

    let running = followed.next();

    assert!(
        running
            .iter()
            .all(|session| session.sign_of_life != SignOfLife::Process)
    );
    // On Linux, a clock that was set forward looks the same, so it isn't ended at once.
    assert_eq!(running.len(), if cfg!(target_os = "linux") { 2 } else { 1 });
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
    assert_eq!(followed.next(), []);
    home.write(&elsewhere(1).path(), elsewhere(1).json());
    assert_eq!(followed.next().len(), 1);
    drop(followed);

    let has_heard = |written_at: Timestamp| {
        let worker = worker(&home, Intervals::default());
        !worker.should_have_heard(&[written_at])
    };
    let now = Now::read().date;
    assert!(has_heard(now) && has_heard(now - 5_000));
    assert!(!has_heard(now - 11_000));
}

#[test]
fn a_watcher_can_only_miss_what_changes_after_it_was_started() {
    let home = Home::new();
    put_from_long_ago(&home, &elsewhere(1));
    let (options, watches) = watched_by_test(Intervals {
        sweep_when_watching: SHORT,
        notification: Duration::ZERO,
        ..watching().intervals
    });
    let followed = Followed::start(&home, SourceMode::Watch, options);
    let watch = watches.recv_timeout(LIMIT).unwrap();
    assert_eq!(followed.next().len(), 1);
    assert!(watch.is_kept());

    put_from_long_ago(&home, &elsewhere(2));

    assert_eq!(followed.next().len(), 2);
    watch.wait_for_end();
}

#[test]
fn a_watcher_in_doubt_is_given_up_without_waiting_for_the_next_sweep() {
    let home = Home::new();
    let mut agent = Agent::start();
    open(&home, &here(&agent));
    let (options, watches) = watched_by_test(Intervals {
        notification: Duration::from_secs(2),
        ..watching().intervals
    });
    let followed = Followed::start(&home, SourceMode::Watch, options);
    let watch = watches.recv_timeout(LIMIT).unwrap();
    assert_eq!(followed.next().len(), 1);
    put_from_long_ago(&home, &elsewhere(1));
    assert_eq!(followed.next().len(), 2);

    agent.kill();

    assert_eq!(followed.next().len(), 1);
    watch.wait_for_end();
}

#[test]
fn a_watcher_is_replaced_when_its_folder_is_and_given_up_when_it_fails() {
    let home = Home::new();
    home.write(&elsewhere(1).path(), elsewhere(1).json());
    let (options, watches) = watched_by_test(watching().intervals);
    let mut followed = Followed::start(&home, SourceMode::Watch, options);
    let first = watches.recv_timeout(LIMIT).unwrap();
    assert_eq!(followed.next().len(), 1);

    home.write(&elsewhere(2).path(), elsewhere(2).json());
    first.say(Signal::Changed);
    assert_eq!(followed.next().len(), 2);
    assert!(first.is_kept() && watches.try_recv().is_err());

    first.say(Signal::Outdated);
    let second = watches.recv_timeout(LIMIT).unwrap();
    first.wait_for_end();

    second.say(Signal::Failed);
    second.wait_for_end();
    home.write(&elsewhere(3).path(), elsewhere(3).json());
    assert_eq!(followed.next().len(), 3);

    followed.follower = None;
    let after_the_end = watches.recv_timeout(LIMIT).err();
    assert_eq!(after_the_end, Some(RecvTimeoutError::Disconnected));
}

#[test]
fn signals_that_follow_each_other_closely_are_gathered() {
    let worker = worker(&Home::new(), watching().intervals);
    for signal in [Signal::Changed, Signal::Changed, Signal::Outdated, Signal::Failed] {
        worker.signals.send(signal).unwrap();
    }
    let start = Instant::now();

    let gathered = worker.receive(NEVER).ok();

    assert_eq!(gathered.unwrap(), [Signal::Changed, Signal::Outdated, Signal::Failed]);
    assert!(start.elapsed() >= SHORT);
}

#[test]
fn a_source_is_left_alone_for_a_whole_pause_unless_it_is_no_longer_followed() {
    let mut worker = worker(&Home::new(), watching().intervals);
    worker.signals.send(Signal::Changed).unwrap();
    let start = Instant::now();
    assert!(worker.rest().is_ok());
    assert!(start.elapsed() >= SHORT);

    worker.pause = NEVER;
    worker.signals.send(Signal::Stop).unwrap();
    assert!(worker.rest().is_err());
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
