#[cfg(test)]
use std::time::Duration;
use std::{
    collections::BTreeSet,
    io,
    sync::{
        Arc, Weak,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::Instant,
};

use jiff::Timestamp;
use lustrum_collect::{
    Follower, News, Online, Status,
    claude_code::{Collected, Item, PARSER_VERSION, RecordError, Report},
};
use lustrum_model::{Following, PollReason, PriceOrigin, SkipReason, Source, SourceState};
use lustrum_prices::{PriceFile, PriceFileError};
use lustrum_store::{Store, WriteError};

use crate::{
    Config, Daemon,
    defects::DefectFinder,
    reindex::During,
    same_folder::{find_same, is_spelled_alike},
    server::ChangeFeed,
    status::StatusBoard,
};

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
}

/// Ends [`Daemon::collect`] from another thread, even before it has begun.
#[derive(Debug, Clone)]
pub struct Stopper(Sender<Event>);

/// Has sources read again by [`Daemon::collect`], even before it has begun.
#[derive(Debug, Clone)]
pub struct Rereader(Sender<Event>);

/// Has the sources read what is new in a session, for as long as [`Daemon::collect`] runs.
#[derive(Debug, Clone)]
pub struct Syncer(Sender<Event>);

/// A sync that someone waits for. Once it is dropped, sources that haven't begun with it leave it out.
#[derive(Debug)]
pub struct Syncing {
    heard: Receiver<SyncNews>,
    _wanted: Arc<()>,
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
    Stop,
}

/// News that a follower waits to have stored. It is told again later if `stored` is dropped instead of used.
#[derive(Debug)]
struct Delivery {
    source: usize,
    news: News,
    stored: Sender<()>,
}

impl Default for Inbox {
    fn default() -> Self {
        let (sender, events) = mpsc::channel();
        Self { sender, events }
    }
}

impl Inbox {
    pub fn stopper(&self) -> Stopper {
        Stopper(self.sender.clone())
    }

    pub(crate) fn rereader(&self) -> Rereader {
        Rereader(self.sender.clone())
    }

    pub(crate) fn syncer(&self) -> Syncer {
        Syncer(self.sender.clone())
    }

    #[cfg(test)]
    pub(crate) fn is_told_to_stop_within(&self, limit: Duration) -> bool {
        matches!(self.events.recv_timeout(limit), Ok(Event::Stop))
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
        let _ = self.0.send(Event::Stop);
    }
}

impl Rereader {
    /// Returns `false` if nothing is collected any more.
    pub fn read_again(&self, source: Option<String>, during: During) -> bool {
        self.0.send(Event::ReadAgain { source, during }).is_ok()
    }
}

impl Syncer {
    pub fn sync(&self, session: &str) -> (Syncing, Canceller) {
        let (news, heard) = mpsc::channel();
        let (news, wanted) = (Arc::new(news), Arc::new(()));
        let canceller = Canceller(Arc::downgrade(&news));
        let _ = self.0.send(Event::Sync {
            session: session.to_owned(),
            waiter: Waiter {
                news,
                wanted: Arc::downgrade(&wanted),
            },
        });
        (Syncing { heard, _wanted: wanted }, canceller)
    }
}

impl Syncing {
    pub fn next(&self, deadline: Instant) -> Result<SyncNews, RecvTimeoutError> {
        self.heard
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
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
    /// Prices what is stored, then collects from every source on this thread until it is told to stop.
    pub fn collect(&mut self, config: &Config, inbox: Inbox) -> Result<(), CollectError> {
        self.store
            .replace_prices(PriceOrigin::Bundled, &PriceFile::bundled()?.prices)?;
        self.store
            .replace_prices(PriceOrigin::Override, &config.price_overrides)?;
        self.status.list(&config.sources);
        self.changes.tell(self.store.last_change()?, &self.status);
        let database = self.claim.folders.data.database();
        let defects = DefectFinder::start(database, Arc::clone(&self.status), Arc::clone(&self.changes))
            .map_err(CollectError::DefectFinder)?;
        // What an earlier start stored can have some even if there is nothing left to collect.
        defects.wake();
        let mut collecting = Collecting {
            events: inbox.events,
            sources: Vec::with_capacity(config.sources.len()),
            store: &mut self.store,
            changes: Arc::clone(&self.changes),
            status: Arc::clone(&self.status),
            defects,
        };
        for source in &config.sources {
            collecting.follow(source, inbox.sender.clone())?;
        }
        tracing::info!("ready");
        collecting.run()
    }
}

// Fields are dropped in this order: dropping a follower waits for the news it is handing over, and news that nobody
// will store any more is only given up once the events are gone.
struct Collecting<'a> {
    events: Receiver<Event>,
    sources: Vec<Followed>,
    store: &'a mut Store,
    changes: Arc<ChangeFeed>,
    status: Arc<StatusBoard>,
    defects: DefectFinder,
}

struct Followed {
    source: Source,
    follower: Follower,
    /// Every one that has been logged since they began to be stored.
    unknown_types: BTreeSet<SkipReason>,
}

impl Collecting<'_> {
    fn follow(&mut self, source: &Source, events: Sender<Event>) -> Result<(), CollectError> {
        let name = &source.name;
        if let Some(old_path) = self.store.source_path(name)? {
            say_if_moved(source, old_path);
        }
        let stored = self.store.source_items(name)?;
        let skipped = self.store.skipped(name, PARSER_VERSION)?;
        let reasons = skipped.values().flatten().map(|skipped| skipped.reason.clone());
        let unknown_types = reasons.collect();
        self.status.note_skipped(name, skipped);
        let index = self.sources.len();
        // A follower has at most one delivery waiting, so each source waits for at most one commit of every other.
        let hand_over = move |news| {
            let (stored, is_stored) = mpsc::channel();
            let delivery = Delivery {
                source: index,
                news,
                stored,
            };
            let _ = events.send(Event::Told(delivery));
            is_stored.recv()
        };
        let follower = Follower::start(source, stored, hand_over).map_err(CollectError::Follower)?;
        self.status.note_progress(name, follower.progress().clone());
        self.sources.push(Followed {
            source: source.clone(),
            follower,
            unknown_types,
        });
        Ok(())
    }

    fn run(mut self) -> Result<(), CollectError> {
        loop {
            let Delivery { source, news, stored } = match self.events.recv() {
                Ok(Event::Told(delivery)) => delivery,
                Ok(Event::ReadAgain { source, during }) => {
                    self.read_again(source.as_deref(), during);
                    continue;
                }
                Ok(Event::Sync { session, waiter }) => {
                    self.sync(&session, &waiter);
                    continue;
                }
                Ok(Event::Stop) | Err(_) => return Ok(()),
            };
            let Some(followed) = self.sources.get_mut(source) else {
                continue;
            };
            let result = followed
                .store(&news, self.store, &self.status)
                .and_then(|()| self.store.last_change());
            match result {
                Ok(last_change) => {
                    let _ = stored.send(());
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
        let sources = self.sources.iter().map(|followed| followed.source.name.clone());
        waiter.tell(SyncNews::Begun {
            sources: sources.collect(),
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
