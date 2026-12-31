#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use jiff::Timestamp;
use lustrum_collect::{
    Follower, News, Online, Status,
    claude_code::{Collected, Item, PARSER_VERSION, RecordError, Report},
};
use lustrum_model::{
    FirstOf, Following, PollReason, Price, PriceCheckFailure, PriceCheckProblem, PriceOrigin, SkipReason, SkippedCount,
    Source, SourceItem, SourceState,
};
use lustrum_prices::{PriceFile, PriceFileError, Update};
use lustrum_store::{Store, WriteError};

use crate::{
    Config, Daemon,
    config::ConfigWatcher,
    defects::DefectFinder,
    live::{LiveSource, LiveTracker},
    prices::{CheckError, PriceList},
    reindex::During,
    same_folder::{find_same, is_spelled_alike},
    schedule::LONGEST_WAIT,
    server::ChangeFeed,
    status::StatusBoard,
    updates::{Releases, UpdateWatcher},
};

/// Before trying again to store a changed configuration. It doubles each time, up to the longest.
const SHORTEST_PAUSE: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(1)
};
const LONGEST_PAUSE: Duration = Duration::from_mins(1);

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CollectError {
    #[error("the bundled prices can't be read: {0}")]
    BundledPrices(#[from] PriceFileError),
    #[error("collecting could not start: {0}")]
    Store(#[source] WriteError),
    #[error("a source could not be followed: {0}")]
    Follower(#[source] io::Error),
    #[error("defects can't be looked for: {0}")]
    DefectFinder(#[source] io::Error),
    #[error("changes to the configuration can't be looked for: {0}")]
    ConfigWatcher(#[source] io::Error),
    #[error("running sessions can't be followed: {0}")]
    Live(#[source] io::Error),
    #[error("the database is damaged. The file is kept, because its history can't be collected again: {0}")]
    Damaged(#[source] WriteError),
}

impl From<WriteError> for CollectError {
    fn from(error: WriteError) -> Self {
        if error.is_corruption() {
            Self::Damaged(error)
        } else {
            Self::Store(error)
        }
    }
}

/// Everything that the thread that owns the store has to see to, in the order it arrived.
#[derive(Debug)]
pub struct Inbox {
    sender: Sender<Event>,
    events: Receiver<Event>,
    must_stop: Arc<AtomicBool>,
    /// How often other sources than before were followed since the start.
    source_changes: Arc<AtomicU64>,
}

/// Ends [`Daemon::collect`] from another thread, even before it has begun.
#[derive(Debug, Clone)]
pub struct Stopper {
    events: Sender<Event>,
    must_stop: Arc<AtomicBool>,
}

/// Has sources read again by [`Daemon::collect`], even before it has begun.
#[derive(Debug, Clone)]
pub struct Rereader(Sender<Event>);

/// Has newer prices looked for by [`Daemon::collect`], even before it has begun.
#[derive(Debug, Clone)]
pub struct PriceChecker(Sender<Event>);

/// Has the sources read what is new in a session, for as long as [`Daemon::collect`] runs.
#[derive(Debug, Clone)]
pub struct Syncer {
    events: Sender<Event>,
    source_changes: Arc<AtomicU64>,
}

/// A sync that someone waits for. Once it is dropped, sources that haven't begun with it leave it out.
#[derive(Debug)]
pub struct Syncing {
    heard: Receiver<SyncNews>,
    _wanted: Arc<()>,
    changes_before: u64,
    source_changes: Arc<AtomicU64>,
}

/// Ends the wait for a sync from another thread.
#[derive(Debug)]
pub struct Canceller(Weak<Sender<SyncNews>>);

/// What is heard after a sync was asked for. Nothing more follows once no source is still at it.
#[derive(Debug, PartialEq, Eq)]
pub enum SyncNews {
    /// These sources were asked, which are all that are followed.
    Begun {
        sources: BTreeSet<String>,
        /// Those of them that may still have what the database says is gone from them, because not everything in them has
        /// been read since they came back or got another folder.
        unsettled: BTreeSet<String>,
    },
    /// Everything that this source has of the session is stored.
    Done {
        source: String,
    },
    Cancelled,
}

/// Where the news of a sync goes.
#[derive(Debug, Clone)]
pub struct Waiter {
    news: Arc<Sender<SyncNews>>,
    wanted: Weak<()>,
}

#[derive(Debug)]
enum Event {
    Told(Delivery),
    ReadAgain {
        /// `None` for every source.
        source: Option<String>,
        during: During,
    },
    Sync {
        session: String,
        waiter: Waiter,
    },
    /// There is another [`NextConfig`].
    Configured,
    /// Whoever sends it has noted in the status that this has begun.
    CheckPrices,
    PricesChecked(Result<Update, CheckError>),
    /// Only wakes, because a stop doesn't wait for what arrived before it.
    Stop,
}

/// The latest configuration that is still to be taken up. An older one never is, because each can take long.
#[derive(Debug, Clone, Default)]
struct NextConfig(Arc<Mutex<Changed>>);

#[derive(Debug, Default)]
struct Changed {
    config: Option<Config>,
    /// How many there have been, including this one.
    count: u64,
}

/// A configuration, and which of the changes since the start it came with.
#[derive(Debug, PartialEq, Eq)]
struct NumberedConfig {
    config: Config,
    number: u64,
}

impl NextConfig {
    fn replace(&self, config: Config) {
        let mut changed = self.lock();
        changed.config = Some(config);
        changed.count += 1;
    }

    fn take(&self) -> Option<NumberedConfig> {
        let mut changed = self.lock();
        let number = changed.count;
        changed.config.take().map(|config| NumberedConfig { config, number })
    }

    fn lock(&self) -> MutexGuard<'_, Changed> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Tells a source that is followed from one that was followed before, even if both have the same name.
type FollowedId = u64;

/// News that a follower waits to have stored.
#[derive(Debug)]
struct Delivery {
    from: FollowedId,
    news: News,
}

impl Default for Inbox {
    fn default() -> Self {
        let (sender, events) = mpsc::channel();
        Self {
            sender,
            events,
            must_stop: Arc::default(),
            source_changes: Arc::default(),
        }
    }
}

impl Inbox {
    pub fn stopper(&self) -> Stopper {
        Stopper {
            events: self.sender.clone(),
            must_stop: Arc::clone(&self.must_stop),
        }
    }

    pub(crate) fn rereader(&self) -> Rereader {
        Rereader(self.sender.clone())
    }

    pub(crate) fn price_checker(&self) -> PriceChecker {
        PriceChecker(self.sender.clone())
    }

    pub(crate) fn syncer(&self) -> Syncer {
        Syncer {
            events: self.sender.clone(),
            source_changes: Arc::clone(&self.source_changes),
        }
    }

    #[cfg(test)]
    pub(crate) fn is_told_to_stop_within(&self, limit: Duration) -> bool {
        matches!(self.events.recv_timeout(limit), Ok(Event::Stop))
    }

    #[cfg(test)]
    pub(crate) fn note_other_sources(&self) {
        self.source_changes.fetch_add(1, SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn next_sync_within(&self, limit: Duration) -> Option<(String, Waiter)> {
        match self.events.recv_timeout(limit) {
            Ok(Event::Sync { session, waiter }) => Some((session, waiter)),
            _ => None,
        }
    }
}

impl Stopper {
    pub fn stop(&self) {
        self.must_stop.store(true, SeqCst);
        let _ = self.events.send(Event::Stop);
    }
}

impl Rereader {
    /// Returns `false` if nothing is collected any more.
    pub fn read_again(&self, source: Option<String>, during: During) -> bool {
        self.0.send(Event::ReadAgain { source, during }).is_ok()
    }
}

impl PriceChecker {
    /// Returns `false` if nothing is collected any more.
    pub fn check(&self) -> bool {
        self.0.send(Event::CheckPrices).is_ok()
    }
}

impl Syncer {
    pub fn sync(&self, session: &str) -> (Syncing, Canceller) {
        let (news, heard) = mpsc::channel();
        let (news, wanted) = (Arc::new(news), Arc::new(()));
        let canceller = Canceller(Arc::downgrade(&news));
        let changes_before = self.source_changes.load(SeqCst);
        let _ = self.events.send(Event::Sync {
            session: session.to_owned(),
            waiter: Waiter {
                news,
                wanted: Arc::downgrade(&wanted),
            },
        });
        let syncing = Syncing {
            heard,
            _wanted: wanted,
            changes_before,
            source_changes: Arc::clone(&self.source_changes),
        };
        (syncing, canceller)
    }
}

impl Syncing {
    pub fn next(&self, deadline: Instant) -> Result<SyncNews, RecvTimeoutError> {
        self.heard
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
    }

    /// Whether other sources may be followed than when it was asked for. It says nothing about them.
    pub fn is_outdated(&self) -> bool {
        self.source_changes.load(SeqCst) != self.changes_before
    }
}

impl Canceller {
    pub fn cancel(&self) {
        if let Some(news) = self.0.upgrade() {
            let _ = news.send(SyncNews::Cancelled);
        }
    }
}

impl Waiter {
    pub fn tell(&self, news: SyncNews) {
        let _ = self.news.send(news);
    }

    pub fn is_waiting(&self) -> bool {
        self.wanted.strong_count() > 0
    }
}

impl Daemon {
    /// Prices what is stored, then collects from every source on this thread until it is told to stop. From then on, it
    /// takes up whatever changes in the configuration file, of which `config` is what it said before.
    pub fn collect(&mut self, config: &Config, inbox: Inbox) -> Result<(), CollectError> {
        let releases = Releases::of_github(self.claim.is_installed);
        self.collect_with(config, inbox, PriceList::of_litellm(), releases)
    }

    fn collect_with(
        &mut self,
        config: &Config,
        inbox: Inbox,
        price_list: PriceList,
        releases: Option<Releases>,
    ) -> Result<(), CollectError> {
        let bundled = PriceFile::bundled()?;
        let downloaded = bundled.without_judged(self.store.prices(PriceOrigin::Downloaded)?);
        self.store.replace_prices_together(&[
            (PriceOrigin::Bundled, &bundled.prices),
            (PriceOrigin::Downloaded, &downloaded),
        ])?;
        let price_overrides = self.store.prices(PriceOrigin::Override)?;
        let folders = &self.claim.folders;
        let live = LiveTracker::start(folders.data.database(), Arc::clone(&self.live)).map_err(CollectError::Live)?;
        let defects = DefectFinder::start(
            folders.data.database(),
            Arc::clone(&self.status),
            Arc::clone(&self.changes),
        )
        .map_err(CollectError::DefectFinder)?;
        let _update_watcher = releases.and_then(|releases| {
            UpdateWatcher::start(releases, Arc::clone(&self.status), Arc::clone(&self.changes))
                .inspect_err(|error| tracing::warn!("newer releases aren't looked for until the next start: {error}"))
                .ok()
        });
        let sender = inbox.sender.clone();
        let next_config = NextConfig::default();
        let mut collecting = Collecting {
            inbox,
            live,
            sources: Vec::with_capacity(config.sources.len()),
            followed_before: 0,
            has_started: false,
            store: &mut self.store,
            changes: Arc::clone(&self.changes),
            status: Arc::clone(&self.status),
            defects,
            price_overrides,
            price_list,
            next_config: next_config.clone(),
            unstored: None,
        };
        collecting.take_up(config)?;
        collecting.has_started = true;
        collecting.live.welcome_subscribers();
        let _config_watcher = ConfigWatcher::start(
            folders.config_file(),
            folders.default_source.clone(),
            config.clone(),
            Arc::clone(&self.status),
            Arc::clone(&self.changes),
            move |config| {
                next_config.replace(config);
                let _ = sender.send(Event::Configured);
            },
        )
        .map_err(CollectError::ConfigWatcher)?;
        tracing::info!("ready");
        collecting.run()
    }
}

struct Collecting<'a> {
    inbox: Inbox,
    /// Dropped before the sources, whose sessions haven't ended only because nobody follows them any more.
    live: LiveTracker,
    sources: Vec<Followed>,
    followed_before: FollowedId,
    /// Whether the sources from the start are followed.
    has_started: bool,
    store: &'a mut Store,
    changes: Arc<ChangeFeed>,
    status: Arc<StatusBoard>,
    defects: DefectFinder,
    /// As they were last stored.
    price_overrides: Vec<Price>,
    price_list: PriceList,
    next_config: NextConfig,
    unstored: Option<Unstored>,
}

/// A configuration that is in use as far as possible, but couldn't be stored.
struct Unstored {
    config: NumberedConfig,
    try_at: Instant,
    pause: Duration,
}

impl Unstored {
    fn time_until_retry(&self) -> Duration {
        self.try_at.saturating_duration_since(Instant::now())
    }

    /// What to store instead, and how long to wait if that fails as well.
    fn retry(self, next: &NextConfig) -> (NumberedConfig, Duration) {
        match next.take() {
            Some(newer) => (newer, SHORTEST_PAUSE),
            None => (self.config, (self.pause * 2).min(LONGEST_PAUSE)),
        }
    }
}

/// What a source is followed from.
struct Known {
    path: Option<String>,
    items: Vec<SourceItem>,
    skipped: BTreeMap<String, Vec<SkippedCount>>,
    is_settled: bool,
}

// Fields are dropped in this order: dropping a follower waits for the news it is handing over, and it only gives that up
// once nobody can say any more whether it was stored.
struct Followed {
    id: FollowedId,
    /// Says whether the news that was last delivered is stored. If it isn't, it is told again later.
    is_stored: Sender<bool>,
    source: Source,
    follower: Follower,
    live: LiveSource,
    /// Whether everything in it was read since it came back or got another folder, if it ever did.
    is_settled: bool,
    /// Every one that has been logged since they began to be stored.
    unknown_types: BTreeSet<SkipReason>,
}

impl Collecting<'_> {
    fn take_up(&mut self, config: &Config) -> Result<(), CollectError> {
        self.follow(config)?;
        self.store
            .replace_prices(PriceOrigin::Override, &config.price_overrides)?;
        self.status.note_prices_stored();
        self.changes.tell(self.store.last_change()?, &self.status);
        // An override can end or begin a defect in the cost of any session, even if it changes no cost.
        if self.price_overrides != config.price_overrides {
            self.price_overrides.clone_from(&config.price_overrides);
            self.note_new_prices();
        } else {
            // What an earlier start stored can have defects even if nothing is collected.
            self.defects.wake();
        }
        Ok(())
    }

    /// Has to be called whenever other prices than before were stored, wherever they come from.
    fn note_new_prices(&self) {
        self.defects.start_over();
        self.live.note_new_prices();
    }

    /// Follows these sources and no others. One that is followed just like that already isn't disturbed.
    fn follow(&mut self, config: &Config) -> Result<(), CollectError> {
        let is_followed = |source: &&Source| self.sources.iter().any(|followed| followed.source == **source);
        let mut added = Vec::new();
        for source in config.sources.iter().filter(|source| !is_followed(source)) {
            let name = &source.name;
            let items = self.store.source_items(name)?;
            let is_back = self.has_started && items.iter().any(|item| item.expired);
            let followed = self.sources.iter().find(|followed| followed.source.name == *name);
            let known = Known {
                path: self.store.source_path(name)?,
                items,
                skipped: self.store.skipped(name, PARSER_VERSION)?,
                is_settled: followed.map_or(!is_back, |followed| followed.is_settled),
            };
            added.push((source, known));
        }
        let mut in_place = config.source_names();
        for (source, known) in &mut added {
            let is_moved = |old_path: &String| !is_spelled_alike(old_path, &source.path);
            if known.path.as_ref().is_some_and(is_moved) {
                in_place.retain(|name| *name != source.name);
                known.items.iter_mut().for_each(|item| item.expired = true);
                known.is_settled = false;
            }
        }
        // Before anything is read from another source, which only completes what has expired. Nothing has changed yet if
        // this fails, so what is said about the sources always agrees with what is stored.
        self.store.expire_other_sources(&in_place)?;
        let is_left = |followed: &mut Followed| {
            let name = &followed.source.name;
            let is_kept = config.sources.contains(&followed.source);
            if !config.sources.iter().any(|source| source.name == *name) {
                tracing::info!(
                    source = name,
                    "the source is no longer followed. What was stored from it is kept"
                );
            } else if !is_kept {
                tracing::info!(
                    source = name,
                    "the source is configured differently, and is followed anew"
                );
            }
            !is_kept
        };
        let left = self.sources.extract_if(.., is_left);
        let left: Vec<_> = left.map(|followed| followed.live).collect();
        self.status.configure(config);
        for (source, known) in added {
            self.start_following(source, known)?;
        }
        // Only now, so that sessions go on in a source that is followed anew.
        drop(left);
        self.changes.tell(self.store.last_change()?, &self.status);
        Ok(())
    }

    fn start_following(&mut self, source: &Source, known: Known) -> Result<(), CollectError> {
        let name = &source.name;
        if let Some(old_path) = known.path {
            say_if_moved(source, old_path);
        }
        let reasons = known.skipped.values().flatten().map(|skipped| skipped.reason.clone());
        let unknown_types = reasons.collect();
        self.status.note_skipped(name, known.skipped);
        self.followed_before += 1;
        let id = self.followed_before;
        let (is_stored, answers) = mpsc::channel();
        let events = self.inbox.sender.clone();
        // A follower has at most one delivery waiting, so each source waits for at most one commit of every other.
        let hand_over = move |news| {
            let _ = events.send(Event::Told(Delivery { from: id, news }));
            if answers.recv() == Ok(true) { Ok(()) } else { Err(()) }
        };
        let follower = Follower::start(source, known.items, hand_over).map_err(CollectError::Follower)?;
        self.status.note_progress(name, follower.progress().clone());
        self.sources.push(Followed {
            id,
            is_stored,
            source: source.clone(),
            follower,
            live: self.live.follow(source).map_err(CollectError::Live)?,
            is_settled: known.is_settled,
            unknown_types,
        });
        Ok(())
    }

    fn run(mut self) -> Result<(), CollectError> {
        while !self.inbox.must_stop.load(SeqCst) {
            match self.next_event() {
                Some(Event::Told(delivery)) => self.store(delivery)?,
                Some(Event::ReadAgain { source, during }) => self.read_again(source.as_deref(), during),
                Some(Event::Sync { session, waiter }) => self.sync(&session, &waiter),
                Some(Event::Configured) => {
                    if let Some(config) = self.next_config.take() {
                        self.reconfigure(config, SHORTEST_PAUSE)?;
                    }
                }
                Some(Event::CheckPrices) => self.check_prices()?,
                Some(Event::PricesChecked(found)) => self.finish_price_check(found)?,
                Some(Event::Stop) => break,
                None => self.do_what_is_due()?,
            }
        }
        Ok(())
    }

    /// `None` when something may be due.
    fn next_event(&self) -> Option<Event> {
        let until_retry = self.unstored.as_ref().map(Unstored::time_until_retry);
        let until_check = self.status.time_until_price_check(Timestamp::now().as_millisecond());
        let Some(wait) = until_retry.into_iter().chain(until_check).min() else {
            return Some(self.inbox.events.recv().unwrap_or(Event::Stop));
        };
        if wait.is_zero() {
            return None;
        }
        match self.inbox.events.recv_timeout(wait.min(LONGEST_WAIT)) {
            Err(RecvTimeoutError::Timeout) => None,
            event => Some(event.unwrap_or(Event::Stop)),
        }
    }

    fn do_what_is_due(&mut self) -> Result<(), CollectError> {
        if let Some(unstored) = self.unstored.take_if(|unstored| unstored.time_until_retry().is_zero()) {
            let (config, pause) = unstored.retry(&self.next_config);
            self.reconfigure(config, pause)?;
        }
        let now = Timestamp::now().as_millisecond();
        if self.status.time_until_price_check(now) == Some(Duration::ZERO) && self.status.note_price_check_begun(now) {
            tracing::info!("newer prices are looked for, as config.toml says");
            self.changes.tell_of_status(&self.status);
            self.check_prices()?;
        }
        Ok(())
    }

    /// As [`Self::take_up`], but if it can't be stored, that is tried again after the pause.
    fn reconfigure(&mut self, numbered: NumberedConfig, pause: Duration) -> Result<(), CollectError> {
        let NumberedConfig { config, number } = &numbered;
        let now = Timestamp::now().as_millisecond();
        let is_kept = |followed: &Followed| config.sources.contains(&followed.source);
        if self.sources.len() != config.sources.len() || !self.sources.iter().all(is_kept) {
            // Before anything of theirs is stored.
            self.inbox.source_changes.fetch_add(1, SeqCst);
        }
        match self.take_up(config) {
            Ok(()) => {
                self.unstored = None;
                self.status.note_configuration_stored(*number);
                tracing::info!("the changed configuration is in use");
                self.changes.tell_of_status(&self.status);
                Ok(())
            }
            Err(CollectError::Store(error)) => {
                tracing::error!("the changed configuration could not be stored, which is tried again later: {error}");
                self.status.note_configuration_not_stored(error.reason(), now);
                self.changes.tell_of_failure(&self.status);
                self.unstored = Some(Unstored {
                    config: numbered,
                    try_at: Instant::now() + pause,
                    pause,
                });
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn store(&mut self, Delivery { from, news }: Delivery) -> Result<(), CollectError> {
        let Some(followed) = self.sources.iter_mut().find(|followed| followed.id == from) else {
            return Ok(());
        };
        let result = followed
            .store(&news, self.store, &self.status)
            .and_then(|()| self.store.last_change());
        match result {
            Ok(last_change) => {
                let _ = followed.is_stored.send(true);
                if let News::Collected(Collected::Read(items)) = &news {
                    let source = &followed.source;
                    let can_be_old = self.status.is_reading_import() || self.status.is_reindexing(&source.name);
                    self.live.note_stored(&source.agent_type, items, can_be_old);
                }
                followed.note(news, self.store, &self.status);
                self.changes.tell(last_change, &self.status);
                self.defects.wake();
            }
            Err(error) if error.is_corruption() => return Err(error.into()),
            Err(error) => {
                let (source, now) = (&followed.source.name, Timestamp::now().as_millisecond());
                tracing::error!(
                    source,
                    "what was collected could not be stored, and is collected again later: {error}"
                );
                self.status.note_storing_failure(source, error.reason(), now);
                self.changes.tell_of_failure(&self.status);
                let _ = followed.is_stored.send(false);
            }
        }
        Ok(())
    }

    fn check_prices(&mut self) -> Result<(), CollectError> {
        let events = self.inbox.sender.clone();
        // Stored first, so that a list which ends the process can't do that again at every start.
        let interrupted = PriceCheckFailure {
            at: Timestamp::now().as_millisecond(),
            problem: PriceCheckProblem::Interrupted,
        };
        let noted = self.store.note_failed_price_check(interrupted);
        let stored = noted.and_then(|()| self.store.prices(PriceOrigin::Downloaded));
        let begun = stored.map_err(CheckError::Store).and_then(|stored| {
            let tell = move |found| {
                let _ = events.send(Event::PricesChecked(found));
            };
            self.price_list.compare(stored, tell).map_err(CheckError::Thread)
        });
        begun.or_else(|error| self.finish_price_check(Err(error)))
    }

    fn finish_price_check(&mut self, found: Result<Update, CheckError>) -> Result<(), CollectError> {
        let now = Timestamp::now().as_millisecond();
        let stored = found.and_then(|Update { prices, skipped }| {
            let has_changed = self.store.update_downloaded_prices(&prices, &skipped, now)?;
            Ok((skipped, has_changed))
        });
        match stored {
            Ok((skipped, has_changed)) => {
                if has_changed {
                    tracing::info!("LiteLLM's price list has newer prices, which are in use");
                    self.note_new_prices();
                } else {
                    tracing::info!("LiteLLM's price list has no newer prices");
                }
                if !skipped.is_empty() {
                    let FirstOf { total, first } = FirstOf::new(skipped.iter().map(String::as_str));
                    tracing::warn!(
                        total,
                        models = first.join(", "),
                        "models keep what they had, because the price listed for them can't be read or can't be right"
                    );
                }
                self.status.note_prices_checked(skipped, has_changed, now);
                match self.store.last_change() {
                    Ok(last_change) => self.changes.tell(last_change, &self.status),
                    Err(error) if error.is_corruption() => return Err(error.into()),
                    Err(error) => {
                        tracing::warn!("the time of the latest change could not be read: {error}");
                        self.changes.tell_of_failure(&self.status);
                    }
                }
                Ok(())
            }
            Err(CheckError::Store(error)) if error.is_corruption() => Err(error.into()),
            Err(error) => {
                tracing::warn!("newer prices could not be looked for: {error}");
                let problem = error.problem();
                let failure = PriceCheckFailure { at: now, problem };
                self.status.note_price_check_failed(failure);
                self.changes.tell_of_status(&self.status);
                match self.store.note_failed_price_check(failure) {
                    Err(error) if error.is_corruption() => Err(error.into()),
                    Err(error) => {
                        tracing::warn!("how looking for newer prices went could not be stored: {error}");
                        Ok(())
                    }
                    Ok(()) => Ok(()),
                }
            }
        }
    }

    fn read_again(&self, source: Option<&str>, during: During) {
        let is_meant = |followed: &&Followed| source.is_none_or(|source| followed.source.name == source);
        for followed in self.sources.iter().filter(is_meant) {
            followed.follower.read_again(during);
        }
    }

    fn sync(&self, session: &str, waiter: &Waiter) {
        if !waiter.is_waiting() {
            return;
        }
        let names = |followed: &Followed| followed.source.name.clone();
        waiter.tell(SyncNews::Begun {
            sources: self.sources.iter().map(names).collect(),
            unsettled: self
                .sources
                .iter()
                .filter(|followed| !followed.is_settled)
                .map(names)
                .collect(),
        });
        for followed in &self.sources {
            let source = followed.source.name.clone();
            let (asking, telling) = (waiter.clone(), waiter.clone());
            followed.follower.sync(
                session,
                move || asking.is_waiting(),
                move || telling.tell(SyncNews::Done { source }),
            );
        }
    }
}

impl Followed {
    fn store(&self, news: &News, store: &mut Store, status: &StatusBoard) -> Result<(), WriteError> {
        let source = &self.source.name;
        match news {
            // Always told before anything is collected, so this is also what registers the source.
            News::Status(told) => store.register_source(&Source {
                state: match told {
                    Status::Offline => SourceState::Offline,
                    Status::Online(_) => SourceState::Online,
                },
                ..self.source.clone()
            }),
            News::Collected(Collected::Read(items)) => {
                store.apply_all(items.iter().map(|item| &item.batch))?;
                let batches = items.iter().map(|item| &item.batch);
                let affected =
                    batches.filter(|batch| !batch.skipped.is_empty() || status.has_skipped(source, &batch.item));
                let counts = affected.map(|batch| Ok((batch.item.clone(), store.skipped_in(source, &batch.item)?)));
                status.note_skipped(source, counts.collect::<Result<_, WriteError>>()?);
                Ok(())
            }
            News::Collected(Collected::Gone(items)) => store.mark_expired(source, items),
            News::HasReadAgain { .. } => Ok(()),
        }
    }

    fn note(&mut self, news: News, store: &Store, status: &StatusBoard) {
        let source = &self.source.name;
        match news {
            News::Status(Status::Offline) => {
                status.note_offline(source);
                tracing::warn!(source, "the source is offline, and is tried again from time to time");
            }
            News::Status(Status::Online(online)) => {
                self.is_settled |= online.is_complete && online.failures.is_empty();
                let now = Timestamp::now().as_millisecond();
                let previously = status.note_online(source, online.clone(), now);
                self.log_online(&online, previously.as_ref(), store);
            }
            News::HasReadAgain { calls } => {
                status.note_reindexed(source, calls);
                tracing::info!(source, "what the source still has was read again");
            }
            News::Collected(Collected::Read(items)) => {
                for item in &items {
                    self.log_skipped(item, store);
                }
            }
            News::Collected(Collected::Gone(items)) => tracing::info!(
                source,
                files = items.len(),
                "files that are gone from the source were marked as such. What was stored from them is kept"
            ),
        }
    }

    fn log_online(&self, online: &Online, previously: Option<&(Online, bool)>, store: &Store) {
        let source = &self.source.name;
        let following = online.following;
        if previously.is_none_or(|(known, was_online)| !was_online || known.following != following) {
            tracing::info!(source, following = name_of(following), "the source is online");
        }
        let known = previously.map(|(known, _)| known);
        if !online.has_sessions_folder && known.is_none_or(|known| known.has_sessions_folder) {
            tracing::warn!(
                source,
                "the source has no projects folder, so there is nothing to collect yet. That is normal for a new \
                 Claude Code folder, but its path may also be wrong"
            );
        }
        let known_failures = known.map_or(&[][..], |known| &known.failures);
        for failure in online
            .failures
            .iter()
            .filter(|failure| !known_failures.contains(failure))
        {
            let (item, error) = (id_of(store, source, &failure.item()), failure.error);
            tracing::warn!(source, item, %error, "part of the source can't be read, and is tried again");
            tracing::debug!(source, item, path = failure.path, "this can't be read");
        }
        let known_files = known.map_or(&[][..], |known| &known.unread_files);
        if online.unread_files.len() > known_files.len() {
            tracing::warn!(
                source,
                files = online.unread_files.len(),
                "sessions have files that Lustrum doesn't know, and doesn't read"
            );
        }
        for path in online.unread_files.iter().filter(|path| !known_files.contains(path)) {
            tracing::debug!(source, path, "nobody reads this");
        }
        if online.is_complete && known.is_none_or(|known| !known.is_complete) {
            tracing::info!(source, "everything that the source has is stored");
        }
    }

    fn log_skipped(&mut self, Item { batch, report, .. }: &Item, store: &Store) {
        if *report == Report::default() {
            return;
        }
        let source = &self.source.name;
        let item = id_of(store, source, &batch.item);
        tracing::debug!(source, item, path = batch.item, "something in this was skipped");
        // A file can have any number of them, so they are logged together.
        let mut malformed: Vec<(RecordError, u64, u64)> = Vec::new();
        for line in &report.malformed_lines {
            match malformed.iter_mut().find(|(error, ..)| *error == line.error) {
                Some((.., lines)) => *lines += 1,
                None => malformed.push((line.error, line.position, 1)),
            }
        }
        for (error, first_position, lines) in malformed {
            tracing::warn!(source, item, first_position, lines, %error, "malformed lines were skipped");
        }
        if let Some(error) = report.malformed_metadata {
            tracing::warn!(source, item, %error, "a subagent's malformed metadata was skipped");
        }
        if report.unmatched_answers > 0 {
            let answers = report.unmatched_answers;
            tracing::warn!(
                source,
                item,
                answers,
                "answers to unknown requests were stored without a model"
            );
        }
        for (unknown, times) in &report.unknown_types {
            let (of, name) = (unknown.of.name(), unknown.name.as_deref());
            if self.unknown_types.insert(unknown.into()) {
                tracing::warn!(source, item, of, name, times, "a type that was never seen before");
            } else {
                tracing::debug!(source, item, of, name, times, "an unknown type was seen again");
            }
        }
    }
}

/// Nothing waits for it, because the old folder may be out of reach, which is a good reason to choose another one.
fn say_if_moved(source: &Source, old_path: String) {
    let (source, path) = (source.name.clone(), source.path.clone());
    if is_spelled_alike(&old_path, &path) {
        return;
    }
    let compare = move || {
        if find_same(&[&old_path, &path]).is_none() {
            tracing::warn!(
                source,
                "the source is another folder than before. What was stored from the old one is kept"
            );
            tracing::debug!(source, old_path, path, "the source was moved");
        }
    };
    if let Err(error) = thread::Builder::new().name("folder".to_owned()).spawn(compare) {
        tracing::warn!(%error, "a source couldn't be compared with its old folder");
    }
}

fn id_of(store: &Store, source: &str, item: &str) -> Option<i64> {
    store.source_item_id(source, item).ok().flatten()
}

fn name_of(following: Following) -> &'static str {
    match following {
        Following::Watching => "watching",
        Following::Polling(PollReason::Configured) => "polling, as configured",
        Following::Polling(PollReason::RemoteFileSystem) => "polling, because it is on a remote file system",
        Following::Polling(PollReason::CannotWatch) => "polling, because it can't be watched",
        Following::Polling(PollReason::MissedChange) => "polling, because watching missed a change",
    }
}
