#[cfg(test)]
mod tests;

use std::{
    cmp::Reverse,
    collections::BTreeMap,
    io::ErrorKind,
    mem,
    path::Path,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use lustrum_collect::{Online, claude_code::Progress};
use lustrum_model::{
    ConfigurationProblem, ConfigurationStatus, ConfigurationWarning, Defect, FirstOf, MalformedLines, PriceCheck,
    PriceCheckFailure, PricesProblem, PricesStatus, Remaining, ServiceFolders, ServiceStatus, SkipReason, SkippedCount,
    Source, SourceState, SourceStatus, StoringFailure, StoringFailureReason, Timestamp, UnknownType, Unreadable,
    UnreadableError, UpdateProblem, UpdateStatus, WaitingConfiguration, WaitingReason,
};
use lustrum_protocol::PROTOCOL_VERSION;

use crate::{
    Config, ConfigError, Folders, Warning, prices,
    schedule::{LONGEST_WAIT, TIME_AFTER_FAILURE, TIME_AFTER_SUCCESS, time_left},
    updates::TIME_AFTER_START,
};

/// For how long a source can say nothing in the middle of its import before nobody waits for its end any more.
const LONGEST_SILENCE: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(60)
};

/// What the service is doing. Whoever does something notes it here, so that a client can be told without waiting for
/// anything.
#[derive(Debug)]
pub struct StatusBoard {
    folders: ServiceFolders,
    database_version: u32,
    configuration: Mutex<Configuration>,
    sources: Mutex<Vec<Entry>>,
    /// `None` until they have been looked for.
    defects: Mutex<Option<FirstOf<Defect>>>,
    prices: Mutex<Prices>,
    has_stored_prices: AtomicBool,
    updates: Mutex<Updates>,
}

#[derive(Debug, Default)]
struct Prices {
    auto_update: bool,
    checking_since: Option<Timestamp>,
    last_check: PriceCheck,
}

impl Prices {
    fn describe(&self, configuration: &Configuration) -> PricesStatus {
        let PriceCheck {
            checked_at,
            changed_at,
            failure,
            skipped,
        } = &self.last_check;
        PricesStatus {
            auto_update: self.auto_update,
            is_paused: self.auto_update && !configuration.is_in_use(),
            checking_since: self.checking_since,
            checked_at: *checked_at,
            changed_at: *changed_at,
            problem: failure.map(|PriceCheckFailure { at, problem }| PricesProblem {
                at,
                kind: problem,
                message: prices::message_of(problem).to_owned(),
            }),
            skipped_models: FirstOf::new(skipped.iter().cloned()),
        }
    }
}

#[derive(Debug, Default)]
struct Updates {
    is_on: bool,
    /// When this service began to look for them. `None` if it never does.
    began_at: Option<Timestamp>,
    /// Kept while it is turned off, so that turning it on again doesn't make the next look due.
    last: UpdateStatus,
}

impl Updates {
    fn describe(&self) -> Option<UpdateStatus> {
        (self.is_on && self.began_at.is_some()).then(|| self.last.clone())
    }

    fn time_until_next(&self, now: Timestamp) -> Option<Duration> {
        let began_at = self.began_at.filter(|_| self.is_on)?;
        let (since, pause) = match (&self.last.problem, self.last.checked_at) {
            (Some(problem), _) => (problem.at, TIME_AFTER_FAILURE),
            (None, Some(checked_at)) => (checked_at, TIME_AFTER_SUCCESS),
            (None, None) => (began_at, TIME_AFTER_START),
        };
        Some(time_left(since, pause, now))
    }
}

#[derive(Debug, Default)]
struct Configuration {
    problem: Option<ConfigurationProblem>,
    /// Since when the file names no source any more, and when that takes effect.
    without_source: Option<(Timestamp, Timestamp)>,
    /// Since when there is a change that is to be taken up at once.
    taking_up_since: Option<Timestamp>,
    /// How many of those there have been.
    changes: u64,
    /// Of the one that is in use.
    warnings: Vec<ConfigurationWarning>,
    storing_failure: Option<StoringFailure>,
}

impl Configuration {
    /// Whether the file says the same as the configuration that is in use, as far as anyone knows.
    fn is_in_use(&self) -> bool {
        self.problem.is_none() && self.without_source.is_none() && self.taking_up_since.is_none()
    }

    fn waiting(&self) -> Option<WaitingConfiguration> {
        let (since, takes_effect_at, reason, message) = match (self.without_source, self.taking_up_since) {
            (Some((since, at)), _) => (
                since,
                Some(at),
                WaitingReason::NamesNoSource,
                "config.toml names no source any more. The sources from before are followed for now, and then the user's \
                 own Claude Code folder is collected instead",
            ),
            (None, Some(since)) if self.storing_failure.is_some() => (
                since,
                None,
                WaitingReason::NotStored,
                "the changed configuration could not be stored, which is tried again",
            ),
            (None, Some(since)) => (
                since,
                None,
                WaitingReason::TakingUp,
                "the changed configuration is being taken up",
            ),
            (None, None) => return None,
        };
        Some(WaitingConfiguration {
            since,
            reason,
            takes_effect_at,
            message: message.to_owned(),
        })
    }
}

#[derive(Debug)]
struct Entry {
    source: Source,
    /// When anything was last heard from it.
    heard_at: Instant,
    state: Option<SourceState>,
    /// What was told when it was last online.
    online: Option<Online>,
    up_to_date_since: Option<Timestamp>,
    reindex: Option<Reindex>,
    progress: Progress,
    /// By item. Items without any are left out.
    skipped: BTreeMap<String, Vec<SkippedCount>>,
    storing_failure: Option<StoringFailure>,
}

/// What the file says, compared with the configuration that is in use or already being taken up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Understood {
    AsBefore,
    /// It is going to be taken up at once.
    Changed,
    NamesNoSource {
        takes_effect_at: Timestamp,
    },
}

#[derive(Debug, Clone, Copy)]
struct Reindex {
    since: Timestamp,
    /// How many of them are still to be carried out.
    calls: u64,
}

impl StatusBoard {
    pub fn new(state_folder: &Path, folders: &Folders, database_version: u32) -> Self {
        let text = |path: &Path| path.display().to_string();
        Self {
            folders: ServiceFolders {
                state: text(state_folder),
                config: text(&folders.config),
                data: text(folders.data.path()),
                default_source: text(&folders.default_source),
            },
            database_version,
            configuration: Mutex::default(),
            sources: Mutex::default(),
            defects: Mutex::default(),
            prices: Mutex::default(),
            has_stored_prices: AtomicBool::new(false),
            updates: Mutex::default(),
        }
    }

    /// Takes the configuration as the one in use. What is known about a source is kept only if nothing about it is
    /// different.
    pub fn configure(&self, config: &Config) {
        self.list(&config.sources);
        self.lock_configuration().warnings = config.warnings.iter().map(Warning::describe).collect();
        self.lock_prices().auto_update = config.auto_update_prices;
        self.lock_updates().is_on = config.check_updates;
    }

    pub fn list(&self, sources: &[Source]) {
        let mut entries = self.lock();
        let mut known = mem::take(&mut *entries);
        entries.extend(sources.iter().map(|source| {
            let index = known.iter().position(|entry| entry.source == *source);
            index.map_or_else(|| Entry::new(source), |index| known.swap_remove(index))
        }));
    }

    pub fn note_configuration_problem(&self, error: &ConfigError, now: Timestamp) {
        let mut configuration = self.lock_configuration();
        let since = configuration.problem.as_ref().map_or(now, |problem| problem.since);
        configuration.problem = Some(ConfigurationProblem {
            since,
            kind: error.kind(),
            place: error.place(),
            message: error.in_full(),
        });
        configuration.without_source = None;
    }

    /// Returns whether it had a problem until now.
    pub fn note_configuration_understood(&self, understood: Understood, now: Timestamp) -> bool {
        let mut configuration = self.lock_configuration();
        configuration.without_source = match understood {
            Understood::NamesNoSource { takes_effect_at } => {
                Some(configuration.without_source.unwrap_or((now, takes_effect_at)))
            }
            Understood::AsBefore | Understood::Changed => None,
        };
        if understood == Understood::Changed {
            configuration.taking_up_since = Some(now);
            configuration.changes += 1;
        }
        configuration.problem.take().is_some()
    }

    pub fn note_configuration_not_stored(&self, reason: StoringFailureReason, now: Timestamp) {
        let failure = &mut self.lock_configuration().storing_failure;
        let since = failure.map_or(now, |failure| failure.since);
        *failure = Some(StoringFailure { since, reason });
    }

    /// `change` says which of the changes was stored, counted from 1. It is then in use, unless there is a newer one.
    pub fn note_configuration_stored(&self, change: u64) {
        let mut configuration = self.lock_configuration();
        configuration.storing_failure = None;
        if change == configuration.changes {
            configuration.taking_up_since = None;
        }
    }

    /// The bundled prices and the overrides of this start are in the database.
    pub fn note_prices_stored(&self) {
        self.has_stored_prices.store(true, SeqCst);
    }

    /// Until then, the database can still have the prices that an earlier start stored.
    pub fn has_stored_prices(&self) -> bool {
        self.has_stored_prices.load(SeqCst)
    }

    pub fn note_progress(&self, source: &str, progress: Progress) {
        self.change(source, |entry| entry.progress = progress);
    }

    pub fn note_skipped(&self, source: &str, skipped: BTreeMap<String, Vec<SkippedCount>>) {
        self.change(source, |entry| {
            for (item, counts) in skipped {
                if counts.is_empty() {
                    entry.skipped.remove(&item);
                } else {
                    entry.skipped.insert(item, counts);
                }
            }
        });
    }

    pub fn has_skipped(&self, source: &str, item: &str) -> bool {
        let has_skipped = self.change(source, |entry| entry.skipped.contains_key(item));
        has_skipped.unwrap_or(false)
    }

    pub fn note_offline(&self, source: &str) {
        self.change(source, |entry| {
            entry.state = Some(SourceState::Offline);
            entry.up_to_date_since = None;
            entry.storing_failure = None;
        });
    }

    /// Returns what was told when it was last online, and whether it still was.
    pub fn note_online(&self, source: &str, online: Online, now: Timestamp) -> Option<(Online, bool)> {
        self.change(source, |entry| {
            let was_online = entry.state.replace(SourceState::Online) == Some(SourceState::Online);
            entry.up_to_date_since = online.is_complete.then(|| entry.up_to_date_since.unwrap_or(now));
            // After a failure, everything is looked at again. Only then has whatever wasn't stored been stored.
            if online.is_complete {
                entry.storing_failure = None;
            }
            let previously = entry.online.replace(online)?;
            Some((previously, was_online))
        })?
    }

    pub fn note_storing_failure(&self, source: &str, reason: StoringFailureReason, now: Timestamp) {
        self.change(source, |entry| {
            entry.up_to_date_since = None;
            let since = entry.storing_failure.map_or(now, |failure| failure.since);
            entry.storing_failure = Some(StoringFailure { since, reason });
        });
    }

    /// Returns whether any source that is meant wasn't waiting for one already, or `None` if there is no source of that
    /// name. Without a name, every source is meant.
    pub fn note_reindex(&self, source: Option<&str>, now: Timestamp) -> Option<bool> {
        let mut entries = self.lock();
        let is_meant = |entry: &&mut Entry| source.is_none_or(|source| entry.source.name == source);
        let mut is_first = source.is_none().then_some(false);
        for entry in entries.iter_mut().filter(is_meant) {
            is_first = Some(is_first == Some(true) || entry.reindex.is_none());
            let reindex = entry.reindex.get_or_insert(Reindex { since: now, calls: 0 });
            reindex.calls += 1;
        }
        is_first
    }

    pub fn note_reindexed(&self, source: &str, calls: u64) {
        self.change(source, |entry| {
            entry.reindex = entry.reindex.and_then(|reindex| {
                let calls = reindex.calls.saturating_sub(calls);
                (calls > 0).then_some(Reindex { calls, ..reindex })
            });
        });
    }

    pub fn note_defects(&self, defects: impl ExactSizeIterator<Item = Defect>) {
        *self.lock_defects() = Some(FirstOf::new(defects));
    }

    /// How long until newer prices may have to be looked for without anyone asking. `None` if that is turned off, or if it
    /// is happening already. It is never due while the user may have turned it off in a file that isn't in use.
    pub fn time_until_price_check(&self, now: Timestamp) -> Option<Duration> {
        let is_paused = !self.lock_configuration().is_in_use();
        let prices = self.lock_prices();
        if !prices.auto_update || prices.checking_since.is_some() {
            return None;
        }
        let time = prices::time_until_due(&prices.last_check, now);
        Some(if is_paused { time.max(LONGEST_WAIT) } else { time })
    }

    /// Returns whether nobody was looking for newer prices already. Whoever gets `true` must see to it that this ends with
    /// one of the notes below.
    pub fn note_price_check_begun(&self, now: Timestamp) -> bool {
        let mut prices = self.lock_prices();
        let is_first = prices.checking_since.is_none();
        prices.checking_since.get_or_insert(now);
        is_first
    }

    /// How an earlier one went.
    pub fn note_last_price_check(&self, check: PriceCheck) {
        self.lock_prices().last_check = check;
    }

    pub fn note_prices_checked(&self, skipped: Vec<String>, has_changed: bool, now: Timestamp) {
        let mut prices = self.lock_prices();
        prices.checking_since = None;
        prices.last_check = PriceCheck {
            checked_at: Some(now),
            changed_at: if has_changed {
                Some(now)
            } else {
                prices.last_check.changed_at
            },
            failure: None,
            skipped,
        };
    }

    pub fn note_price_check_failed(&self, failure: PriceCheckFailure) {
        let mut prices = self.lock_prices();
        prices.checking_since = None;
        prices.last_check.failure = Some(failure);
    }

    /// This service looks for newer releases from now on, whenever the configuration allows it.
    pub fn note_updates_begun(&self, now: Timestamp) {
        self.lock_updates().began_at = Some(now);
    }

    /// How long until a newer release may have to be looked for. `None` if nobody wants that. It is never due while the user
    /// may have turned it off in a file that isn't in use.
    pub fn time_until_update_check(&self, now: Timestamp) -> Option<Duration> {
        let is_paused = !self.lock_configuration().is_in_use();
        let time = self.lock_updates().time_until_next(now)?;
        Some(if is_paused { time.max(LONGEST_WAIT) } else { time })
    }

    /// `newer` is the version of the latest release if that is newer than this service.
    pub fn note_update_checked(&self, newer: Option<String>, now: Timestamp) {
        self.lock_updates().last = UpdateStatus {
            version: newer,
            checked_at: Some(now),
            problem: None,
        };
    }

    pub fn note_update_check_failed(&self, problem: UpdateProblem) {
        self.lock_updates().last.problem = Some(problem);
    }

    pub fn is_importing(&self) -> bool {
        self.lock().iter().any(Entry::is_importing)
    }

    pub fn is_reindexing(&self, source: &str) -> bool {
        let entries = self.lock();
        let mut of_source = entries.iter().filter(|entry| entry.source.name == source);
        of_source.any(|entry| entry.reindex.is_some())
    }

    /// Whether something is being imported right now. A source that has never answered, or no longer does, may never go
    /// on.
    pub fn is_reading_import(&self) -> bool {
        let entries = self.lock();
        let is_answering = |entry: &&Entry| entry.state.is_some() && entry.heard_at.elapsed() < LONGEST_SILENCE;
        entries.iter().filter(is_answering).any(Entry::is_importing)
    }

    pub fn describe(&self) -> ServiceStatus {
        let entries = self.lock();
        let configuration = self.lock_configuration();
        ServiceStatus {
            program_version: env!("CARGO_PKG_VERSION").to_owned(),
            protocol_version: PROTOCOL_VERSION,
            database_version: self.database_version,
            folders: self.folders.clone(),
            configuration: ConfigurationStatus {
                problem: configuration.problem.clone(),
                waiting: configuration.waiting(),
                warnings: FirstOf::new(configuration.warnings.iter().cloned()),
            },
            sources: entries.iter().map(Entry::describe).collect(),
            defects: self.lock_defects().clone(),
            prices: self.lock_prices().describe(&configuration),
            update: self.lock_updates().describe(),
            storing_failure: longest_failure(&entries, &configuration),
        }
    }

    /// Everything that is worth telling a client of without being asked.
    pub fn describe_without_progress(&self) -> ServiceStatus {
        let mut status = self.describe();
        for source in &mut status.sources {
            source.remaining = None;
        }
        status
    }

    fn change<T>(&self, source: &str, change: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        let mut entries = self.lock();
        let entry = entries.iter_mut().find(|entry| entry.source.name == source);
        entry.map(|entry| {
            entry.heard_at = Instant::now();
            change(entry)
        })
    }

    fn lock_configuration(&self) -> MutexGuard<'_, Configuration> {
        self.configuration.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_defects(&self) -> MutexGuard<'_, Option<FirstOf<Defect>>> {
        self.defects.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_prices(&self) -> MutexGuard<'_, Prices> {
        self.prices.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_updates(&self) -> MutexGuard<'_, Updates> {
        self.updates.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.sources.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn longest_failure(entries: &[Entry], configuration: &Configuration) -> Option<StoringFailure> {
    let failures = entries.iter().filter_map(|entry| entry.storing_failure);
    let failures = failures.chain(configuration.storing_failure);
    failures.min_by_key(|failure| failure.since)
}

fn name_of(error: ErrorKind) -> UnreadableError {
    match error {
        ErrorKind::PermissionDenied => UnreadableError::PermissionDenied,
        ErrorKind::ResourceBusy | ErrorKind::ExecutableFileBusy => UnreadableError::Busy,
        ErrorKind::TimedOut => UnreadableError::TimedOut,
        _ => UnreadableError::Other,
    }
}

impl Entry {
    fn new(source: &Source) -> Self {
        Self {
            source: source.clone(),
            heard_at: Instant::now(),
            state: None,
            online: None,
            up_to_date_since: None,
            reindex: None,
            progress: Progress::default(),
            skipped: BTreeMap::new(),
            storing_failure: None,
        }
    }

    fn is_importing(&self) -> bool {
        self.state != Some(SourceState::Offline) && self.up_to_date_since.is_none()
    }

    fn remaining(&self) -> Option<Remaining> {
        match self.state {
            Some(SourceState::Online) if self.is_importing() || self.reindex.is_some() => self.progress.remaining(),
            Some(SourceState::Online) => Some(self.progress.remaining().unwrap_or_default()),
            _ => None,
        }
    }

    fn describe(&self) -> SourceStatus {
        let is_online = self.state == Some(SourceState::Online);
        let online = self.online.as_ref();
        let (failures, unread_files) = online.map_or((&[][..], &[][..]), |online| {
            (online.failures.as_slice(), online.unread_files.as_slice())
        });
        let (malformed_lines, unknown_types) = self.describe_skipped();
        SourceStatus {
            name: self.source.name.clone(),
            path: self.source.path.clone(),
            mode: self.source.mode,
            state: self.state,
            following: online.filter(|_| is_online).map(|online| online.following),
            has_sessions_folder: online.filter(|_| is_online).map(|online| online.has_sessions_folder),
            up_to_date_since: self.up_to_date_since,
            reindexing_since: self.reindex.map(|reindex| reindex.since),
            remaining: self.remaining(),
            unreadable: FirstOf::new(failures.iter().map(|failure| Unreadable {
                path: failure.path.clone(),
                error: name_of(failure.error),
            })),
            unrecognised_files: FirstOf::new(unread_files.iter().cloned()),
            malformed_lines,
            unknown_types: FirstOf::new(unknown_types.into_iter()),
        }
    }

    fn describe_skipped(&self) -> (Vec<MalformedLines>, Vec<UnknownType>) {
        let mut sums: BTreeMap<&SkipReason, (u64, u64)> = BTreeMap::new();
        for SkippedCount { reason, times } in self.skipped.values().flatten() {
            let (sum, files) = sums.entry(reason).or_default();
            *sum += times;
            *files += 1;
        }
        let (mut malformed, mut unknown) = (Vec::new(), Vec::new());
        for (reason, (times, files)) in sums {
            match reason {
                SkipReason::Malformed { error } => malformed.push(MalformedLines {
                    error: error.clone(),
                    lines: times,
                    files,
                }),
                SkipReason::UnknownType { of, name } => unknown.push(UnknownType {
                    of: of.clone(),
                    name: name.clone(),
                    times,
                    files,
                }),
            }
        }
        unknown.sort_by_key(|unknown| Reverse(unknown.times));
        (malformed, unknown)
    }
}
