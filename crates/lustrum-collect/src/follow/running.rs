#[cfg(test)]
mod tests;

use std::{
    any::Any,
    fmt, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use lustrum_model::{Following, Source, SourceMode, Timestamp};
use notify::{Event, RecursiveMode};

use super::{
    choose_following,
    schedule::{Intervals, Now},
    watcher::{has_moved, start_patiently, watch},
};
use crate::{
    RunningSession, SignOfLife, UnreachableSource,
    claude_code::{SessionFiles, process_of},
};

type Tell = Box<dyn FnMut(Vec<RunningSession>) + Send>;

/// Follows which sessions of one source are open, in the background until it is dropped. Has a thread of its own, so
/// that it never waits for transcripts that are being read.
pub struct RunningFollower {
    tell: Arc<Mutex<Option<Tell>>>,
    signals: Sender<Signal>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signal {
    Changed,
    /// The folder of the files has come or gone, or is a different one now.
    Outdated,
    /// Something is no longer watched.
    Failed,
    Stop,
}

impl RunningFollower {
    /// Tells of all of them as soon as it knows, even if there are none, and then each time that anything changes. None are
    /// open in a source that can't be reached. Nothing is told any more once this has been dropped.
    pub fn start(source: &Source, tell: impl FnMut(Vec<RunningSession>) + Send + 'static) -> io::Result<Self> {
        Self::start_with(Options::default(), source, tell)
    }

    fn start_with(
        options: Options,
        source: &Source,
        tell: impl FnMut(Vec<RunningSession>) + Send + 'static,
    ) -> io::Result<Self> {
        let tell: Arc<Mutex<Option<Tell>>> = Arc::new(Mutex::new(Some(Box::new(tell))));
        let (signals, received) = mpsc::channel();
        let worker = Worker {
            files: SessionFiles::new(source),
            mode: source.mode,
            pause: options.intervals.shortest_pause,
            intervals: options.intervals,
            start_watcher: options.start_watcher,
            tell: Arc::clone(&tell),
            told: None,
            signals: signals.clone(),
            received,
            has_missed_change: false,
            doubt: Doubt::default(),
        };
        let span = tracing::error_span!("sessions", source = source.name);
        thread::Builder::new()
            .name("sessions".to_owned())
            .spawn(move || span.in_scope(|| worker.run()))?;
        Ok(Self { tell, signals })
    }
}

impl Drop for RunningFollower {
    fn drop(&mut self) {
        *lock(&self.tell) = None;
        let _ = self.signals.send(Signal::Stop);
    }
}

impl fmt::Debug for RunningFollower {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("RunningFollower").finish_non_exhaustive()
    }
}

/// Watches a folder and what is in it for as long as what it returns is kept.
type StartWatcher = Box<dyn Fn(&Path, &Sender<Signal>) -> notify::Result<Box<dyn Any>> + Send>;

struct Options {
    intervals: Intervals,
    start_watcher: StartWatcher,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            intervals: Intervals::default(),
            start_watcher: Box::new(watch_folder),
        }
    }
}

struct Worker {
    files: SessionFiles,
    mode: SourceMode,
    intervals: Intervals,
    start_watcher: StartWatcher,
    tell: Arc<Mutex<Option<Tell>>>,
    /// `None` until it has told of any, or that there are none.
    told: Option<Vec<RunningSession>>,
    signals: Sender<Signal>,
    received: Receiver<Signal>,
    has_missed_change: bool,
    doubt: Doubt,
    pause: Duration,
}

/// Whether the watcher has missed a change. It gets some more time to tell of one that was found without it, because the
/// machine may have been asleep, and the watcher with it.
#[derive(Debug, Default)]
struct Doubt(Option<Instant>);

impl Doubt {
    fn is_certain(&mut self, was_notified: bool, has_found_late_change: bool, now: Instant, limit: Duration) -> bool {
        if was_notified {
            self.0 = None;
        } else if has_found_late_change {
            self.0.get_or_insert(now);
        }
        self.0
            .is_some_and(|since| now.saturating_duration_since(since) >= limit)
    }
}

struct Stopped;

impl Worker {
    fn run(mut self) {
        loop {
            match self.follow() {
                Ok(Stopped) => return,
                Err(error) => tracing::debug!(%error, "the open sessions can't be followed for now"),
            }
            self.tell(Vec::new());
            if self.rest().is_err() {
                return;
            }
            self.pause = self.intervals.longer_pause(self.pause);
        }
    }

    fn follow(&mut self) -> Result<Stopped, UnreachableSource> {
        let is_remote = self.files.volume()?.is_remote;
        let mut watcher = self.start_watcher()?;
        let mut is_first = true;
        let mut was_notified = false;
        loop {
            let changed = self.files.read()?;
            self.pause = self.intervals.shortest_pause;
            let now = Instant::now();
            let is_late = !is_first && self.should_have_heard(&changed);
            let limit = self.intervals.notification;
            if watcher.is_some() && self.doubt.is_certain(was_notified, is_late, now, limit) {
                self.has_missed_change = true;
                watcher = None;
            }
            is_first = false;
            let running = self.files.running(is_remote, now);
            let has_process = |session: &RunningSession| session.sign_of_life == SignOfLife::Process;
            // Nothing tells when a process ends without tidying up.
            let is_unsure = self.doubt.0.is_some() || self.files.is_unsettled();
            let wait = if watcher.is_none() || is_unsure || running.iter().any(has_process) {
                self.intervals.poll
            } else {
                self.intervals.sweep_when_watching
            };
            self.tell(running);
            let signals = match self.receive(wait) {
                Ok(signals) => signals,
                Err(stopped) => return Ok(stopped),
            };
            was_notified = !signals.is_empty();
            if signals.contains(&Signal::Failed) {
                watcher = None;
            } else if signals.contains(&Signal::Outdated) && watcher.is_some() {
                watcher = self.start_watcher()?;
            }
        }
    }

    fn start_watcher(&self) -> Result<Option<Box<dyn Any>>, UnreachableSource> {
        let following = choose_following(self.mode, self.has_missed_change, || self.files.volume())?;
        if following != Following::Watching {
            return Ok(None);
        }
        Ok((self.start_watcher)(&self.files.folder(), &self.signals)
            .inspect_err(|error| tracing::debug!(%error, "the open sessions can't be watched"))
            .ok())
    }

    fn should_have_heard(&self, changed: &[Timestamp]) -> bool {
        let limit = Timestamp::try_from(self.intervals.notification.as_millis()).unwrap_or(Timestamp::MAX);
        let latest = Now::read().date.saturating_sub(limit);
        changed.iter().any(|written_at| *written_at < latest)
    }

    fn tell(&mut self, running: Vec<RunningSession>) {
        if self.told.as_ref() != Some(&running)
            && let Some(tell) = lock(&self.tell).as_mut()
        {
            tell(running.clone());
            self.told = Some(running);
        }
    }

    /// Waits for that long, or until shortly after the first signal.
    fn receive(&self, wait: Duration) -> Result<Vec<Signal>, Stopped> {
        let mut signals = Vec::new();
        match self.received.recv_timeout(wait) {
            Ok(signal) => signals.push(signal),
            Err(RecvTimeoutError::Timeout) => return Ok(signals),
            Err(RecvTimeoutError::Disconnected) => return Err(Stopped),
        }
        if signals != [Signal::Stop] {
            self.collect_until(Instant::now() + self.intervals.gathering, &mut signals);
        }
        if signals.contains(&Signal::Stop) {
            return Err(Stopped);
        }
        Ok(signals)
    }

    fn rest(&self) -> Result<(), Stopped> {
        let mut signals = Vec::new();
        self.collect_until(Instant::now() + self.pause, &mut signals);
        if signals.contains(&Signal::Stop) {
            return Err(Stopped);
        }
        Ok(())
    }

    fn collect_until(&self, end: Instant, signals: &mut Vec<Signal>) {
        while let Ok(signal) = self
            .received
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            if !signals.contains(&signal) {
                signals.push(signal);
            }
            if signal == Signal::Stop {
                return;
            }
        }
    }
}

fn watch_folder(folder: &Path, signals: &Sender<Signal>) -> notify::Result<Box<dyn Any>> {
    let root = folder.parent().unwrap_or(folder);
    let watcher = start_patiently(|| {
        let (watched, signals): (PathBuf, _) = (folder.to_owned(), signals.clone());
        let handler = move |event| {
            if let Some(signal) = signal_of(&watched, event) {
                let _ = signals.send(signal);
            }
        };
        watch(root, folder, RecursiveMode::NonRecursive, handler)
    });
    Ok(Box::new(watcher?))
}

/// `None` if it can't concern an open session.
fn signal_of(folder: &Path, event: notify::Result<Event>) -> Option<Signal> {
    let event = match event {
        Ok(event) if event.need_rescan() => return Some(Signal::Changed),
        Ok(event) => event,
        Err(error) => {
            tracing::debug!(%error, "watching the open sessions failed");
            return Some(Signal::Failed);
        }
    };
    let concerns = |path: &Path| {
        if folder.starts_with(path) {
            return has_moved(event.kind).then_some(Signal::Outdated);
        }
        let name = path.strip_prefix(folder).ok()?.to_str()?;
        process_of(name).map(|_| Signal::Changed)
    };
    let mut signals = event.paths.iter().filter_map(|path| concerns(path));
    let first = signals.next()?;
    Some(if signals.any(|signal| signal == Signal::Outdated) {
        Signal::Outdated
    } else {
        first
    })
}

fn lock(tell: &Mutex<Option<Tell>>) -> MutexGuard<'_, Option<Tell>> {
    tell.lock().unwrap_or_else(PoisonError::into_inner)
}
