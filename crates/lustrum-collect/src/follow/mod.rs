mod running;
mod schedule;
#[cfg(test)]
mod tests;
mod watcher;

use std::{
    any::Any,
    convert::Infallible,
    io,
    ops::{Bound, RangeBounds},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use lustrum_model::{Following, PollReason, Source, SourceItem, SourceMode, Timestamp};

use crate::{
    UnreachableSource,
    claude_code::{Change, CollectError, Collected, Collector, Failure, Progress, Scope, Watched},
    volume::Volume,
};
pub use running::RunningFollower;
use schedule::{Intervals, Look, Now, Schedule};
use watcher::{Report, Reporter, WatcherId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// Told first, and then each time that it changes.
    Status(Status),
    Collected(Collected),
    /// As many calls of [`Follower::read_again`] have been carried out, and what they led to has been stored.
    HasReadAgain {
        calls: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// It can't be reached, and is tried again from time to time.
    Offline,
    Online(Online),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Online {
    pub following: Following,
    /// Everything that couldn't be read the last time it was looked at.
    pub failures: Vec<Failure>,
    /// As in [`Collector::unread_files`].
    pub unread_files: Vec<String>,
    /// Whether it has the folder that its sessions are kept in. A new one only gets it with its first session.
    pub has_sessions_folder: bool,
    /// Whether everything that it had when it came online has been stored, apart from the failures.
    pub is_complete: bool,
}

fn choose_following(
    mode: SourceMode,
    has_missed_change: bool,
    volume: impl FnOnce() -> Result<Volume, UnreachableSource>,
) -> Result<Following, UnreachableSource> {
    Ok(match mode {
        SourceMode::Poll => Following::Polling(PollReason::Configured),
        _ if has_missed_change => Following::Polling(PollReason::MissedChange),
        SourceMode::Auto if volume()?.is_remote => Following::Polling(PollReason::RemoteFileSystem),
        SourceMode::Auto | SourceMode::Watch => Following::Watching,
    })
}

/// Collects from one source in the background until it is dropped.
///
/// Dropping it waits only for news that is being handed over. None follows, and what was being read is read again the
/// next time.
#[derive(Debug)]
pub struct Follower {
    gate: Gate,
    signals: Sender<Signal>,
    progress: Progress,
}

impl Follower {
    /// `stored` is everything that is stored about the source's items. `hand_over` must only return once the news is
    /// stored. After an error, it is told again following a pause.
    pub fn start<E>(
        source: &Source,
        stored: impl IntoIterator<Item = SourceItem>,
        hand_over: impl FnMut(News) -> Result<(), E> + Send + 'static,
    ) -> io::Result<Self> {
        Self::start_with(Options::default(), source, stored, hand_over)
    }

    fn start_with<E>(
        options: Options,
        source: &Source,
        stored: impl IntoIterator<Item = SourceItem>,
        mut hand_over: impl FnMut(News) -> Result<(), E> + Send + 'static,
    ) -> io::Result<Self> {
        let gate = Gate(Arc::new(Mutex::new(Some(Box::new(move |news| {
            hand_over(news).is_ok()
        })))));
        let (signals, received) = mpsc::channel();
        let collector = Collector::new(source, stored);
        let progress = collector.progress().clone();
        let worker = Worker {
            watched: collector.watched(),
            collector,
            mode: source.mode,
            pause: options.intervals.shortest_pause,
            intervals: options.intervals,
            start_watcher: options.start_watcher,
            gate: gate.clone(),
            signals: signals.clone(),
            received,
            watcher: 0,
            has_missed_change: false,
            is_complete: false,
            calls_to_read_again: 0,
            told: None,
            syncs: Vec::new(),
        };
        let span = tracing::error_span!("collector", source = source.name);
        thread::Builder::new()
            .name("collector".to_owned())
            .spawn(move || span.in_scope(|| worker.run()))?;
        Ok(Self {
            gate,
            signals,
            progress,
        })
    }

    /// How far the current look has got, for as long as the source is followed.
    pub fn progress(&self) -> &Progress {
        &self.progress
    }

    /// Reads again, from the start, every file with anything in it that may have happened during that time. If files are
    /// being read, it begins after them. Ends with [`News::HasReadAgain`].
    pub fn read_again(&self, during: impl RangeBounds<Timestamp>) {
        let during = (during.start_bound().cloned(), during.end_bound().cloned());
        let _ = self.signals.send(Signal::ReadAgain(during));
    }

    /// Reads what is new in the transcripts of one session. If files are being read, it begins after them. `done` is
    /// called once everything that they held is stored, and dropped if that can't be done now or isn't wanted any more.
    pub fn sync(
        &self,
        session: &str,
        is_wanted: impl Fn() -> bool + Send + 'static,
        done: impl FnOnce() + Send + 'static,
    ) {
        let _ = self.signals.send(Signal::Sync(Sync {
            session: session.to_owned(),
            is_wanted: Box::new(is_wanted),
            done: Box::new(done),
        }));
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        *self.gate.lock() = None;
        let _ = self.signals.send(Signal::Stop);
    }
}

type HandOver = Box<dyn FnMut(News) -> bool + Send>;

/// Holds the way to hand news over for as long as anyone wants it.
#[derive(Clone)]
struct Gate(Arc<Mutex<Option<HandOver>>>);

impl std::fmt::Debug for Gate {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Gate").finish_non_exhaustive()
    }
}

impl Gate {
    fn lock(&self) -> MutexGuard<'_, Option<HandOver>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hand_over(&self, news: News) -> Result<(), Interruption> {
        let mut gate = self.lock();
        let hand_over = gate.as_mut().ok_or(Interruption::Stopped)?;
        if hand_over(news) {
            Ok(())
        } else {
            Err(Interruption::Failed)
        }
    }
}

#[derive(Debug)]
enum Signal {
    Watcher(WatcherId, Report),
    ReadAgain((Bound<Timestamp>, Bound<Timestamp>)),
    Sync(Sync),
    Stop,
}

struct Sync {
    session: String,
    is_wanted: Box<dyn Fn() -> bool + Send>,
    done: Box<dyn FnOnce() + Send>,
}

impl std::fmt::Debug for Sync {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Sync").finish_non_exhaustive()
    }
}

/// Why a source can't be followed for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interruption {
    Stopped,
    Unreachable,
    /// News couldn't be handed over, or this machine is out of threads.
    Failed,
}

impl From<UnreachableSource> for Interruption {
    fn from(_: UnreachableSource) -> Self {
        Self::Unreachable
    }
}

impl From<CollectError<Self>> for Interruption {
    fn from(error: CollectError<Self>) -> Self {
        match error {
            CollectError::Unreachable(error) => error.into(),
            CollectError::Thread(error) => {
                tracing::warn!(%error, "a source couldn't be read for now");
                Self::Failed
            }
            CollectError::HandOver(interruption) => interruption,
        }
    }
}

/// Watches for as long as what it returns is kept.
type StartWatcher = Box<dyn FnMut(&Watched, &Reporter) -> notify::Result<Box<dyn Any>> + Send>;

struct Options {
    intervals: Intervals,
    start_watcher: StartWatcher,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            intervals: Intervals::default(),
            start_watcher: Box::new(|watched, reporter| Ok(Box::new(watcher::start(watched, reporter)?))),
        }
    }
}

struct Worker {
    collector: Collector,
    watched: Watched,
    mode: SourceMode,
    intervals: Intervals,
    start_watcher: StartWatcher,
    gate: Gate,
    signals: Sender<Signal>,
    received: Receiver<Signal>,
    /// The only one that is listened to.
    watcher: WatcherId,
    has_missed_change: bool,
    is_complete: bool,
    calls_to_read_again: u64,
    pause: Duration,
    told: Option<Status>,
    /// What was asked for and hasn't been done yet, the oldest first.
    syncs: Vec<Sync>,
}

impl Worker {
    fn run(mut self) {
        loop {
            let Err(interruption) = self.follow();
            let result = match interruption {
                Interruption::Unreachable => self.tell(Status::Offline),
                _ => Err(interruption),
            };
            if result == Err(Interruption::Stopped) || self.rest() == Err(Interruption::Stopped) {
                return;
            }
        }
    }

    fn follow(&mut self) -> Result<Infallible, Interruption> {
        self.is_complete = false;
        self.collector.check()?;
        let (mut following, mut watcher) = self.start_following()?;
        let mut is_outdated = false;
        let mut schedule = Schedule::new(self.intervals, watcher.is_some(), Instant::now());
        loop {
            self.tell(Status::Online(Online {
                following,
                failures: self.collector.failures(),
                unread_files: self.collector.unread_files().map(str::to_owned).collect(),
                has_sessions_folder: self.watched.has_projects()?,
                is_complete: self.is_complete,
            }))?;
            let wait = if self.syncs.is_empty() {
                schedule.wait(Instant::now())
            } else {
                Duration::ZERO
            };
            let reports = self.receive(wait)?;
            self.sync_one()?;
            let now = Now::read();
            let mut fallback = None;
            for report in reports {
                match report {
                    Report::Changed(Change::Transcript(path)) => schedule.report(path, false, now.at),
                    Report::Changed(Change::Folder(path)) => schedule.report(path, true, now.at),
                    Report::Changed(Change::Watched) => {
                        is_outdated = true;
                        schedule.sweep_soon(now.at);
                    }
                    Report::Unknown => schedule.sweep_soon(now.at),
                    Report::Failed => fallback = Some(PollReason::CannotWatch),
                }
            }
            if schedule.has_missed_change(now.at) {
                self.has_missed_change = true;
                fallback = Some(PollReason::MissedChange);
            }
            if fallback.is_none()
                && let Some(look) = schedule.next(now)
            {
                if is_outdated && look == Look::Everything {
                    is_outdated = false;
                    // Started before the last one stops, so that nothing goes unnoticed in between.
                    match self.start_following()? {
                        (Following::Polling(reason), _) => fallback = Some(reason),
                        (Following::Watching, started) => watcher = started,
                    }
                }
                let found = self.look(&look)?;
                schedule.finish(self.collector.failing(), found, Instant::now());
            }
            if let Some(reason) = fallback {
                // A source that has just gone needs to be tried again, and not polled.
                self.collector.check()?;
                self.watcher += 1;
                drop(watcher.take());
                following = Following::Polling(reason);
                schedule = Schedule::new(self.intervals, false, Instant::now());
            }
        }
    }

    fn start_following(&mut self) -> Result<(Following, Option<Box<dyn Any>>), UnreachableSource> {
        let chosen = choose_following(self.mode, self.has_missed_change, || self.watched.volume())?;
        if chosen != Following::Watching {
            return Ok((chosen, None));
        }
        let watcher = self.start_watcher();
        let following = match watcher {
            Some(_) => Following::Watching,
            None => Following::Polling(PollReason::CannotWatch),
        };
        Ok((following, watcher))
    }

    fn start_watcher(&mut self) -> Option<Box<dyn Any>> {
        self.watcher += 1;
        let reporter = Reporter {
            watcher: self.watcher,
            signals: self.signals.clone(),
        };
        match (self.start_watcher)(&self.watched, &reporter) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                tracing::debug!(%error, "a source can't be watched");
                None
            }
        }
    }

    fn look(&mut self, look: &Look) -> Result<Vec<(PathBuf, Timestamp)>, Interruption> {
        let scope = match look {
            Look::Everything => Scope::Everything,
            Look::ChangedSince(since) => Scope::ChangedSince(*since),
            Look::Only(paths) => Scope::Only(paths),
        };
        let mut found = Vec::new();
        self.collector.collect(scope, |collected| {
            if let Collected::Read(items) = &collected {
                found.extend(items.iter().map(|item| (item.batch.item.clone(), item.modified_at)));
            }
            self.gate.hand_over(News::Collected(collected))
        })?;
        if *look == Look::Everything {
            self.pause = self.intervals.shortest_pause;
            self.is_complete = true;
            if self.calls_to_read_again > 0 {
                let calls = self.calls_to_read_again;
                self.gate.hand_over(News::HasReadAgain { calls })?;
                self.calls_to_read_again = 0;
            }
        }
        let found = found.into_iter();
        Ok(found.map(|(name, at)| (self.collector.path_of(&name), at)).collect())
    }

    /// Reads one session for everyone who waits for it. The others have to wait until everything else that is due has
    /// had its turn, so that no number of them keeps it from being read.
    fn sync_one(&mut self) -> Result<(), Interruption> {
        self.syncs.retain(|sync| (sync.is_wanted)());
        let Some(session) = self.syncs.first().map(|sync| sync.session.clone()) else {
            return Ok(());
        };
        let of_session: Vec<_> = self.syncs.extract_if(.., |sync| sync.session == session).collect();
        let failures = self.collector.collect(Scope::Session(&session), |collected| {
            self.gate.hand_over(News::Collected(collected))
        })?;
        if failures.is_empty() {
            for sync in of_session {
                (sync.done)();
            }
        }
        Ok(())
    }

    fn tell(&mut self, status: Status) -> Result<(), Interruption> {
        if self.told.as_ref() != Some(&status) {
            self.gate.hand_over(News::Status(status.clone()))?;
            self.told = Some(status);
        }
        Ok(())
    }

    fn rest(&mut self) -> Result<(), Interruption> {
        let end = Instant::now() + self.pause;
        self.pause = self.intervals.longer_pause(self.pause);
        self.syncs.clear();
        while let Some(rest) = end.checked_duration_since(Instant::now()) {
            self.receive(rest)?;
            self.syncs.clear();
        }
        Ok(())
    }

    /// Waits until there is at least one signal, or for that long.
    fn receive(&mut self, wait: Duration) -> Result<Vec<Report>, Interruption> {
        let first = match self.received.recv_timeout(wait) {
            Ok(signal) => Some(signal),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Err(Interruption::Stopped),
        };
        let mut reports = Vec::new();
        for signal in first.into_iter().chain(self.received.try_iter()) {
            match signal {
                Signal::Stop => return Err(Interruption::Stopped),
                Signal::ReadAgain(during) => {
                    self.collector.read_again(during);
                    self.calls_to_read_again += 1;
                    reports.push(Report::Unknown);
                }
                Signal::Sync(sync) => self.syncs.push(sync),
                Signal::Watcher(watcher, report) if watcher == self.watcher => reports.push(report),
                Signal::Watcher(..) => {}
            }
        }
        Ok(reports)
    }
}
