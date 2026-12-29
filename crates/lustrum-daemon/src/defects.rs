use std::{
    collections::BTreeMap,
    io, mem,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use lustrum_model::Defect;
use lustrum_store::{OpenError, ReadError, ReadOnlyStore};

use crate::{server::ChangeFeed, status::StatusBoard};

/// From a change until its sessions are looked at, so that a session that is running isn't looked at all the time.
const PAUSE: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(2)
};

/// Until a search that failed, or that waits for the end of an import, is tried again, unless something changes sooner.
const TIME_TO_RETRY: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(60)
};

#[derive(Debug, thiserror::Error)]
enum FindError {
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error(transparent)]
    Read(#[from] ReadError),
}

/// Looks for sessions with a defect in the background, until it is dropped.
#[derive(Debug)]
pub struct DefectFinder {
    wake: Option<SyncSender<()>>,
    must_start_over: Arc<AtomicBool>,
    has_stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl DefectFinder {
    /// Drop it before the writer closes the database, which can't remove its log while anyone else has it open.
    pub fn start(database: PathBuf, status: Arc<StatusBoard>, changes: Arc<ChangeFeed>) -> io::Result<Self> {
        let (wake, woken) = mpsc::sync_channel(1);
        let has_stopped = Arc::<AtomicBool>::default();
        let must_start_over = Arc::<AtomicBool>::default();
        let search = Search {
            database,
            status,
            changes,
            must_start_over: Arc::clone(&must_start_over),
            has_stopped: Arc::clone(&has_stopped),
            checked: None,
            defects: BTreeMap::new(),
        };
        let thread = thread::Builder::new()
            .name("defects".to_owned())
            .spawn(move || search.run(&woken))?;
        Ok(Self {
            wake: Some(wake),
            must_start_over,
            has_stopped,
            thread: Some(thread),
        })
    }

    /// Says that something has changed that can concern every session, such as which models have a price of the user's own.
    pub fn start_over(&self) {
        self.must_start_over.store(true, Relaxed);
        self.wake();
    }

    /// Says that something was stored, or that an import has ended. It never waits.
    pub fn wake(&self) {
        if let Some(wake) = &self.wake {
            let _ = wake.try_send(());
        }
    }
}

impl Drop for DefectFinder {
    fn drop(&mut self) {
        self.has_stopped.store(true, Relaxed);
        self.wake = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Search {
    database: PathBuf,
    status: Arc<StatusBoard>,
    changes: Arc<ChangeFeed>,
    must_start_over: Arc<AtomicBool>,
    has_stopped: Arc<AtomicBool>,
    /// The latest change that has been looked at.
    checked: Option<i64>,
    /// By the ID of the session in the database.
    defects: BTreeMap<i64, Defect>,
}

impl Search {
    fn run(mut self, woken: &Receiver<()>) {
        let (mut has_failed, mut is_due) = (false, false);
        while wait(woken, is_due) && rest(woken) {
            is_due = true;
            // Its end wakes this again, but it may never come.
            if self.status.is_reading_import() {
                continue;
            }
            if self.must_start_over.swap(false, Relaxed) {
                self.checked = None;
            }
            let result = self.look();
            if let Err(error) = &result
                && !has_failed
            {
                tracing::warn!(
                    "sessions could not be compared with their recorded totals, which is tried again: {error}"
                );
            }
            has_failed = result.is_err();
            is_due = has_failed;
        }
    }

    /// Reads one session at a time, because the writer can't tidy up its log while anything is being read.
    fn look(&mut self) -> Result<(), FindError> {
        let started = Instant::now();
        let mut database = ReadOnlyStore::open(&self.database)?;
        let snapshot = database.snapshot()?;
        let latest = snapshot.position().change_number;
        let mut sessions = snapshot.sessions_with_total(self.checked)?;
        drop(snapshot);
        // A message can move to another session, which only shows there.
        sessions.extend(self.defects.keys());
        let mut defects = self.defects.clone();
        let looked_at = sessions.len();
        for session in sessions {
            if self.has_stopped.load(Relaxed) {
                return Ok(());
            }
            match database.snapshot()?.defect(session)? {
                Some(defect) => {
                    tracing::debug!(session, ?defect.measure, defect.computed, defect.recorded, "a session has a defect");
                    defects.insert(session, defect);
                }
                None => {
                    defects.remove(&session);
                }
            }
        }
        let known = mem::replace(&mut self.defects, defects).len();
        self.checked = Some(latest);
        self.status.note_defects(largest_first(&self.defects).into_iter());
        self.changes.tell_of_status(&self.status);
        let milliseconds = started.elapsed().as_millis();
        tracing::debug!(
            sessions = looked_at,
            milliseconds,
            "sessions were compared with their recorded totals"
        );
        if self.defects.len() > known {
            tracing::warn!(
                sessions = self.defects.len(),
                "more usage was computed for some sessions than was recorded for them, so something is counted wrongly"
            );
        }
        Ok(())
    }
}

fn largest_first(defects: &BTreeMap<i64, Defect>) -> Vec<Defect> {
    let share = |defect: &Defect| defect.computed as f64 / defect.recorded as f64;
    let mut defects: Vec<_> = defects.values().cloned().collect();
    defects.sort_by(|one, other| share(other).total_cmp(&share(one)));
    defects
}

/// Returns `false` if there is nothing more to look for.
fn wait(woken: &Receiver<()>, is_due: bool) -> bool {
    if is_due {
        woken.recv_timeout(TIME_TO_RETRY) != Err(RecvTimeoutError::Disconnected)
    } else {
        woken.recv().is_ok()
    }
}

/// Returns `false` if there is nothing more to look for.
fn rest(woken: &Receiver<()>) -> bool {
    let end = Instant::now() + PAUSE;
    loop {
        match woken.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok(()) => {}
            Err(RecvTimeoutError::Timeout) => return true,
            Err(RecvTimeoutError::Disconnected) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use lustrum_collect::Online;
    use lustrum_model::{
        Batch, Following, Measure, Message, ModelCall, ModelCallKind, Positions, Price, PriceOrigin, RecordedTotal,
        RecordedUsage, Source, SourceMode, SourceState, ThreadId, ThreadKey, Timestamp, TokenRates, Tokens,
    };
    use lustrum_store::Store;
    use tempfile::TempDir;

    use super::*;
    use crate::{DataFolder, Folders, captured_log::CapturedLog};

    const PATIENCE: Duration = Duration::from_secs(60);

    struct Home {
        folder: TempDir,
        store: Store,
        status: Arc<StatusBoard>,
    }

    impl Home {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let mut store = Store::open(folder.path().join("lustrum.db")).unwrap();
            let source = Source {
                name: "home".to_owned(),
                path: "/home/sam/.claude".to_owned(),
                agent_type: "claude-code".to_owned(),
                mode: SourceMode::Auto,
                state: SourceState::Online,
            };
            store.register_source(&source).unwrap();
            let folders = Folders {
                config: "/config".into(),
                data: DataFolder::new(folder.path()),
                default_source: "/claude".into(),
            };
            let status = Arc::new(StatusBoard::new(Path::new("/state"), &folders, 1));
            status.list(&[source]);
            Self { folder, store, status }
        }

        fn finder(&self) -> DefectFinder {
            let database = self.folder.path().join("lustrum.db");
            DefectFinder::start(database, Arc::clone(&self.status), Arc::default()).unwrap()
        }

        fn store(&mut self, session: &str, ended_at: Timestamp, output: u64, recorded: Option<u64>) {
            self.store.apply(&batch(session, ended_at, output, recorded)).unwrap();
        }

        fn is_complete(&self, is_complete: bool) {
            let online = Online {
                following: Following::Watching,
                failures: Vec::new(),
                unread_files: Vec::new(),
                has_sessions_folder: true,
                is_complete,
            };
            self.status.note_online("home", online, 1);
        }

        /// The sessions with a defect, or `None` before they have been looked for.
        fn found(&self) -> Option<Vec<String>> {
            let defects = self.status.describe().defects?;
            Some(defects.first.into_iter().map(|defect| defect.session.id).collect())
        }

        #[track_caller]
        fn wait_until_found(&self, sessions: &[&str]) {
            let started = Instant::now();
            while self.found().is_none_or(|found| found != sessions) {
                assert!(started.elapsed() < PATIENCE, "{:?}", self.found());
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn batch(session: &str, ended_at: Timestamp, output: u64, recorded: Option<u64>) -> Batch {
        let recorded = recorded.map(|output| total(session, ended_at, output));
        Batch {
            source: "home".to_owned(),
            item: format!("{session} {ended_at}"),
            parser_version: 1,
            reading: 1,
            messages: vec![message(session, ended_at, output)],
            recorded_totals: recorded.into_iter().collect(),
            ..Batch::default()
        }
    }

    fn message(session: &str, ended_at: Timestamp, output: u64) -> Message {
        let call = ModelCall {
            kind: ModelCallKind::Message,
            model: Some("model-a".to_owned()),
            speed: None,
            inference_region: None,
            web_searches: 0,
            tokens: Tokens {
                output,
                ..Tokens::default()
            },
        };
        Message {
            id: format!("{session} {ended_at}"),
            thread: ThreadKey {
                session: session.to_owned(),
                thread: ThreadId::Main,
            },
            positions: Positions { first: 0, last: 0 },
            occurred_at: ended_at,
            ended_at,
            turn: None,
            location: None,
            stop_reason: None,
            skill: None,
            effort: None,
            context_tokens: None,
            model_calls: vec![call],
            tool_calls: Vec::new(),
        }
    }

    fn total(session: &str, latest_message_at: Timestamp, output: u64) -> RecordedTotal {
        let usage = RecordedUsage {
            model: Some("model-a".to_owned()),
            web_searches: 0,
            input_tokens: 0,
            output_tokens: output,
            thinking_tokens: None,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cache_write_5m_tokens: None,
            cache_write_1h_tokens: None,
            cost_nanodollars: None,
        };
        RecordedTotal {
            session: session.to_owned(),
            position: 1,
            latest_message_at: Some(latest_message_at),
            starts_at: None,
            usage: vec![usage],
        }
    }

    #[test]
    fn defects_come_and_go_with_what_is_stored() {
        let mut home = Home::new();
        home.is_complete(true);
        home.store("pear", 1, 2_000, Some(1_000));
        home.store("plum", 1, 100, Some(100));
        let finder = home.finder();

        finder.wake();
        home.wait_until_found(&["pear"]);
        let [defect] = home.status.describe().defects.unwrap().first.try_into().unwrap();
        assert_eq!(
            (
                defect.model.as_deref(),
                defect.measure,
                defect.computed,
                defect.recorded
            ),
            (Some("model-a"), Measure::Output, 2_000, 1_000)
        );

        // The largest share comes first, however late its session was stored and however little that is.
        home.store("fig", 1, 300, Some(100));
        finder.wake();
        home.wait_until_found(&["fig", "pear"]);

        // The total of a session that goes on isn't current any more.
        home.store("pear", 2, 1, None);
        finder.wake();
        home.wait_until_found(&["fig"]);
    }

    #[test]
    fn only_another_defect_is_warned_about() {
        let mut home = Home::new();
        let mut search = Search {
            database: home.folder.path().join("lustrum.db"),
            status: Arc::clone(&home.status),
            changes: Arc::default(),
            must_start_over: Arc::default(),
            has_stopped: Arc::default(),
            checked: None,
            defects: BTreeMap::new(),
        };
        let log = CapturedLog::default();
        let mut warnings = || {
            log.during(|| search.look()).unwrap();
            log.count("something is counted wrongly")
        };

        home.store("plum", 1, 100, Some(100));
        assert_eq!(warnings(), 0);
        home.store("pear", 1, 200, Some(100));
        assert_eq!(warnings(), 1);
        assert_eq!(warnings(), 1);
    }

    #[test]
    fn changes_in_quick_succession_are_looked_at_together() {
        let (wake, woken) = mpsc::channel();
        for _ in 0..3 {
            wake.send(()).unwrap();
        }
        let started = Instant::now();

        assert!(rest(&woken));

        assert!(started.elapsed() >= PAUSE);
        assert!(woken.try_recv().is_err());
    }

    #[test]
    fn nothing_is_looked_for_until_an_import_has_ended() {
        let mut home = Home::new();
        home.is_complete(false);
        home.store("pear", 1, 200, Some(100));
        let finder = home.finder();

        finder.wake();
        thread::sleep(PAUSE * 5);
        assert_eq!(home.found(), None);

        home.is_complete(true);
        finder.wake();
        home.wait_until_found(&["pear"]);
    }

    #[test]
    fn a_source_that_never_answers_does_not_keep_defects_from_being_found() {
        let mut home = Home::new();
        home.store("pear", 1, 200, Some(100));
        let finder = home.finder();

        finder.wake();

        home.wait_until_found(&["pear"]);
    }

    #[test]
    fn a_source_that_hangs_in_its_import_does_not_keep_defects_from_being_found_for_ever() {
        let mut home = Home::new();
        home.is_complete(false);
        home.store("pear", 1, 200, Some(100));
        let finder = home.finder();

        finder.wake();

        // Nothing wakes it again.
        home.wait_until_found(&["pear"]);
    }

    #[test]
    fn an_override_that_changes_no_cost_ends_the_defects_in_it() {
        let mut home = Home::new();
        home.is_complete(true);
        let price = Price {
            model: "model-a".to_owned(),
            starts_at: 0,
            rates: TokenRates {
                input: 0,
                output: 1_000_000_000,
                cache_read: None,
                cache_write_5m: None,
                cache_write_1h: None,
            },
            long_context: None,
            web_search_nanodollars: None,
            speed_multipliers: BTreeMap::new(),
            inference_region_multipliers: BTreeMap::new(),
        };
        let prices = [price];
        home.store.replace_prices(PriceOrigin::Bundled, &prices).unwrap();
        let mut batch = batch("pear", 1, 100, Some(100));
        batch.recorded_totals[0].usage[0].cost_nanodollars = Some(1);
        home.store.apply(&batch).unwrap();
        let finder = home.finder();
        finder.wake();
        home.wait_until_found(&["pear"]);

        home.store.replace_prices(PriceOrigin::Override, &prices).unwrap();
        finder.start_over();

        home.wait_until_found(&[]);
    }

    #[test]
    fn a_search_that_fails_is_tried_again_by_itself() {
        let mut home = Home::new();
        home.is_complete(true);
        home.store("pear", 1, 200, Some(100));
        let Home { folder, store, status } = home;
        drop(store);
        let (database, elsewhere) = (folder.path().join("lustrum.db"), folder.path().join("elsewhere.db"));
        fs::rename(&database, &elsewhere).unwrap();
        let finder = DefectFinder::start(database.clone(), Arc::clone(&status), Arc::default()).unwrap();

        finder.wake();
        thread::sleep(PAUSE * 5);
        assert_eq!(status.describe().defects, None);
        fs::rename(&elsewhere, &database).unwrap();

        let started = Instant::now();
        while status.describe().defects.is_none_or(|defects| defects.total != 1) {
            assert!(started.elapsed() < PATIENCE);
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn it_stops_at_once_and_leaves_the_log_to_the_writer() {
        let mut home = Home::new();
        home.is_complete(true);
        for number in 0..200 {
            home.store(&format!("session-{number}"), 1, 200, Some(100));
        }
        for wait in 0..20 {
            let finder = home.finder();
            finder.wake();
            thread::sleep(PAUSE + Duration::from_millis(wait));
            drop(finder);
        }
        let Home { folder, store, .. } = home;

        drop(store);

        assert!(!folder.path().join("lustrum.db-wal").exists());
    }
}
