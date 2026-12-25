use std::{
    collections::BTreeMap,
    mem,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use lustrum_model::Timestamp;

#[derive(Debug, Clone, Copy)]
pub struct Intervals {
    /// From a notification until it is looked into, so that those that follow it at once are looked into together.
    pub gathering: Duration,
    pub sweep_when_watching: Duration,
    pub sweep_when_polling: Duration,
    pub poll: Duration,
    /// How long after a change a file is still polled between sweeps.
    pub recent: Duration,
    /// The longest that a notification may take.
    pub notification: Duration,
    /// Before trying again what has just failed. It doubles each time, up to the longest.
    pub shortest_pause: Duration,
    pub longest_pause: Duration,
}

impl Default for Intervals {
    fn default() -> Self {
        Self {
            gathering: Duration::from_millis(100),
            sweep_when_watching: Duration::from_mins(5),
            sweep_when_polling: Duration::from_secs(30),
            poll: Duration::from_secs(2),
            recent: Duration::from_mins(10),
            notification: Duration::from_secs(10),
            shortest_pause: Duration::from_secs(1),
            longest_pause: Duration::from_mins(1),
        }
    }
}

impl Intervals {
    /// How often the time that a notification takes is counted.
    fn count(&self) -> Duration {
        self.notification / 10
    }

    pub fn longer_pause(&self, pause: Duration) -> Duration {
        (pause * 2).min(self.longest_pause)
    }
}

/// The same moment on the clock that measures time, and on the one that files are dated by.
#[derive(Debug, Clone, Copy)]
pub struct Now {
    pub at: Instant,
    pub date: Timestamp,
}

impl Now {
    pub fn read() -> Self {
        Self {
            at: Instant::now(),
            date: jiff::Timestamp::now().as_millisecond(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Everything,
    ChangedSince(Timestamp),
    Only(Vec<PathBuf>),
}

#[derive(Debug, Clone, Copy)]
struct Retry {
    at: Instant,
    pause: Duration,
}

/// When to look at a source that can be reached, and at what.
#[derive(Debug)]
pub struct Schedule {
    intervals: Intervals,
    is_watching: bool,
    is_sweeping: bool,
    sweep_at: Instant,
    /// Counted from the end of the last look, so that looks never pile up.
    poll_at: Instant,
    /// No sweep that wasn't planned starts sooner.
    rested_at: Instant,
    /// What the watcher has reported since the last look, and whether it is a folder.
    reported: BTreeMap<PathBuf, bool>,
    gathered_at: Option<Instant>,
    /// What couldn't be read, and new folders: files can appear in one before it is watched itself.
    again: BTreeMap<PathBuf, Retry>,
    /// What the current look tries again, and the pause before it.
    retried: BTreeMap<PathBuf, Duration>,
    /// Since when the watcher should have reported every change. `None` if it may have missed some for a known reason.
    complete_since: Option<Timestamp>,
    expected: Option<Expected>,
    /// Changes that a sweep found and the watcher may have missed, and how long it still has to report each.
    suspected: BTreeMap<PathBuf, Duration>,
    /// Up to when that time has been counted.
    counted_at: Instant,
}

/// Which changes a sweep must have been told of.
#[derive(Debug)]
struct Expected {
    since: Timestamp,
    until: Timestamp,
    reported: Vec<PathBuf>,
}

impl Expected {
    fn misses(&self, path: &Path, modified_at: Timestamp) -> bool {
        (self.since..=self.until).contains(&modified_at) && !self.reported.iter().any(|known| path.starts_with(known))
    }
}

impl Schedule {
    /// Starts with a sweep. When watching, the watcher must already have started.
    pub fn new(intervals: Intervals, is_watching: bool, now: Instant) -> Self {
        Self {
            intervals,
            is_watching,
            is_sweeping: false,
            sweep_at: now,
            poll_at: now,
            rested_at: now,
            reported: BTreeMap::new(),
            gathered_at: None,
            again: BTreeMap::new(),
            retried: BTreeMap::new(),
            complete_since: None,
            expected: None,
            suspected: BTreeMap::new(),
            counted_at: now,
        }
    }

    pub fn report(&mut self, path: PathBuf, is_folder: bool, now: Instant) {
        self.suspected.retain(|suspected, _| !suspected.starts_with(&path));
        self.reported.insert(path, is_folder);
        self.gathered_at.get_or_insert(now + self.intervals.gathering);
    }

    /// Sweeps soon, because any number of changes may not be reported.
    pub fn sweep_soon(&mut self, now: Instant) {
        self.complete_since = None;
        self.suspected.clear();
        let soon = self.rested_at.max(now + self.intervals.gathering);
        self.sweep_at = self.sweep_at.min(soon);
    }

    pub fn wait(&self, now: Instant) -> Duration {
        let next = if self.is_watching {
            let again = self.again.values().map(|retry| retry.at);
            again.chain(self.gathered_at).min()
        } else {
            Some(self.poll_at)
        };
        let mut next = next.map_or(self.sweep_at, |next| next.min(self.sweep_at));
        if !self.suspected.is_empty() {
            next = next.min(self.counted_at + self.intervals.count());
        }
        next.saturating_duration_since(now)
    }

    /// Whether the watcher has missed a change. Everything that it has sent must have been passed to [`Self::report`].
    pub fn has_missed_change(&mut self, now: Instant) -> bool {
        let count = self.intervals.count();
        if now.saturating_duration_since(self.counted_at) < count {
            return false;
        }
        self.counted_at = now;
        for left in self.suspected.values_mut() {
            // Never more than that, because the machine may have been asleep, and the watcher with it.
            *left = left.saturating_sub(count);
        }
        self.suspected.values().any(Duration::is_zero)
    }

    /// `None` if nothing is due. Otherwise [`Self::finish`] must follow the look.
    pub fn next(&mut self, now: Now) -> Option<Look> {
        self.is_sweeping = self.sweep_at <= now.at;
        if self.is_sweeping {
            self.expect_reported(now.date);
            self.take_again(|_| true);
            self.take_reported(now.at);
            return Some(Look::Everything);
        }
        if !self.is_watching {
            let recent = milliseconds(self.intervals.recent);
            return (self.poll_at <= now.at).then(|| Look::ChangedSince(now.date.saturating_sub(recent)));
        }
        let mut paths = self.take_again(|retry| retry.at <= now.at);
        if self.gathered_at.is_some_and(|at| at <= now.at) {
            paths.extend(self.take_reported(now.at));
        }
        (!paths.is_empty()).then_some(Look::Only(paths))
    }

    /// `failing` is everything that can't be read, and `found` what the look handed over and when that was modified.
    pub fn finish(&mut self, failing: Vec<PathBuf>, found: Vec<(PathBuf, Timestamp)>, now: Instant) {
        let retried = mem::take(&mut self.retried);
        self.poll_at = now + self.intervals.poll;
        if self.is_sweeping {
            self.rested_at = now + self.intervals.poll;
            self.sweep_at = now
                + if self.is_watching {
                    self.intervals.sweep_when_watching
                } else {
                    self.intervals.sweep_when_polling
                };
        }
        if self.is_watching {
            for path in failing {
                let pause = retried.get(&path).map(|pause| self.intervals.longer_pause(*pause));
                let pause = pause.unwrap_or(self.intervals.shortest_pause);
                self.again.entry(path).or_insert(Retry { at: now + pause, pause });
            }
        }
        if let Some(expected) = self.expected.take() {
            if self.suspected.is_empty() {
                self.counted_at = now;
            }
            for (path, modified_at) in found {
                if expected.misses(&path, modified_at) {
                    self.suspected.entry(path).or_insert(self.intervals.notification);
                }
            }
        }
    }

    fn expect_reported(&mut self, date: Timestamp) {
        let since = self.complete_since.replace(date);
        self.expected = since.filter(|_| self.is_watching).map(|since| Expected {
            since,
            until: date.saturating_sub(milliseconds(self.intervals.notification)),
            reported: self.reported.keys().chain(self.again.keys()).cloned().collect(),
        });
    }

    fn take_reported(&mut self, now: Instant) -> Vec<PathBuf> {
        self.gathered_at = None;
        let reported = mem::take(&mut self.reported);
        for (path, _) in reported.iter().filter(|(_, is_folder)| **is_folder) {
            let pause = self.intervals.shortest_pause;
            self.again.insert(path.clone(), Retry { at: now + pause, pause });
        }
        reported.into_keys().collect()
    }

    fn take_again(&mut self, is_due: impl Fn(&Retry) -> bool) -> Vec<PathBuf> {
        let due: Vec<_> = self.again.extract_if(.., |_, retry| is_due(retry)).collect();
        self.retried
            .extend(due.iter().map(|(path, retry)| (path.clone(), retry.pause)));
        due.into_iter().map(|(path, _)| path).collect()
    }
}

fn milliseconds(duration: Duration) -> Timestamp {
    Timestamp::try_from(duration.as_millis()).unwrap_or(Timestamp::MAX)
}
