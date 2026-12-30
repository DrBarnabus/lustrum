mod checkpoint;
mod disk;
mod links;
mod progress;
mod reader;
mod scan;
#[cfg(test)]
pub(crate) mod tests;
mod transcript;
mod watched;

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    io::{self, ErrorKind},
    iter, mem,
    ops::{Bound, RangeBounds},
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::SystemTime,
};

use lustrum_model::{Batch, Remaining, Source, SourceItem, ThreadKey, Timestamp};

use super::{PARSER_VERSION, WORKTREE_FOLDER, parser::Launch, report::Report};
use crate::{UnreachableSource, project::Resolver};
use checkpoint::Checkpoint;
pub(super) use disk::{Disk, Stamp};
use links::Links;
pub use progress::Progress;
pub use reader::BUFFER_LENGTH;
use reader::{Known, Outcome, Reading, Task};
use scan::{Found, Scan};
use transcript::{Transcript, described_by};
pub(crate) use watched::{Change, Watched};

pub const MOST_READERS: usize = 4;
/// How many messages, client requests and tool results are handed over at once, unless a single batch has more.
const MOST_FACTS: usize = 4000;

/// Which files to look at.
#[derive(Debug, Clone, Copy)]
pub enum Scope<'a> {
    Everything,
    /// Lists every main thread and the subagents of sessions that changed since then, and nothing else.
    ChangedSince(Timestamp),
    /// Files, and folders with everything in them, whether or not they still exist. Those that hold no transcripts are
    /// ignored. Each must start with the path of the source.
    Only(&'a [PathBuf]),
    /// Every transcript of the session with that ID, whether or not it is known yet.
    Session(&'a str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Collected {
    /// Each batch must be stored as a whole. It is fastest to store all of them in a single commit.
    Read(Vec<Item>),
    /// The names of items that must be marked as expired.
    Gone(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub batch: Batch,
    /// What was skipped in this batch.
    pub report: Report,
    /// When the transcript or its metadata last changed, whichever is later.
    pub modified_at: Timestamp,
    pub finished: Option<Finished>,
    /// When the main thread last got a prompt, whether or not it has a reply yet.
    pub prompted_at: Option<Timestamp>,
    pub launches: Vec<Launch>,
}

/// A thread that had done its work then. It has gone on if anything happened in it later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    pub thread: ThreadKey,
    pub at: Timestamp,
}

/// As [`io::Error::kind`], which on Windows doesn't know the errors for something that another program has locked.
fn kind_of(error: &io::Error) -> ErrorKind {
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;

    match error.raw_os_error() {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) if cfg!(windows) => ErrorKind::ResourceBusy,
        _ => error.kind(),
    }
}

/// A file or folder that couldn't be read. It is tried again the next time it is looked at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// Relative to the source, with `/` between names.
    pub path: String,
    pub error: ErrorKind,
}

impl Failure {
    /// The name of the item that is incomplete because of it, unless a folder couldn't be read.
    pub fn item(&self) -> String {
        described_by(&self.path).unwrap_or_else(|| self.path.clone())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CollectError<E> {
    #[error(transparent)]
    Unreachable(#[from] UnreachableSource),
    #[error("a thread to read files with couldn't be started: {0}")]
    Thread(#[source] io::Error),
    #[error(transparent)]
    HandOver(E),
}

#[derive(Debug)]
struct Plan {
    /// The most recently modified first.
    tasks: Vec<Task>,
    gone: Vec<String>,
    failures: Vec<Failure>,
    unread: BTreeSet<String>,
    /// Those that failed before, and will only do so again if they still can't be read.
    retried: Vec<String>,
}

/// Reads what is new in the transcripts of one source.
#[derive(Debug)]
pub struct Collector {
    source: String,
    disk: Disk,
    /// Everything that is stored, by name.
    items: BTreeMap<String, Known>,
    links: Links,
    /// `None` while the source hasn't been reached.
    resolver: Option<Resolver>,
    /// As of the last look, because the projects can be moved to another disk.
    lists_open_files_exactly: bool,
    /// What couldn't be read the last time it was looked at.
    failing: BTreeMap<String, ErrorKind>,
    /// Files of sessions that nobody reads, unless they are known to be of no use. `None` before everything has been
    /// looked at.
    unread: Option<BTreeSet<String>>,
    progress: Progress,
}

impl Collector {
    /// `stored` is everything that is stored about the source's items.
    pub fn new(source: &Source, stored: impl IntoIterator<Item = SourceItem>) -> Self {
        let items = stored.into_iter().map(|item| {
            let known = Known {
                reading: item.reading,
                is_expired: item.expired,
                read_again: false,
                checkpoint: Checkpoint::decode(&item.checkpoint),
            };
            (item.name, known)
        });
        let items = items.collect();
        Self {
            source: source.name.clone(),
            disk: Disk::new(&source.path),
            links: links_of(&items),
            items,
            resolver: None,
            lists_open_files_exactly: false,
            failing: BTreeMap::new(),
            unread: None,
            progress: Progress::default(),
        }
    }

    /// Reads files from the start the next time they are looked at, if anything in them may have happened then.
    pub fn read_again(&mut self, during: impl RangeBounds<Timestamp>) {
        for known in self.items.values_mut() {
            let events = known.checkpoint.as_ref().and_then(|checkpoint| checkpoint.events);
            known.read_again |= events.is_none_or(|(first, last)| {
                let starts_in_time = match during.start_bound() {
                    Bound::Included(start) => last >= *start,
                    Bound::Excluded(start) => last > *start,
                    Bound::Unbounded => true,
                };
                let ends_in_time = match during.end_bound() {
                    Bound::Included(end) => first <= *end,
                    Bound::Excluded(end) => first < *end,
                    Bound::Unbounded => true,
                };
                starts_in_time && ends_in_time
            });
        }
    }

    /// Hands over what is new, the most recently modified files first. `hand_over` must only return once it is stored,
    /// because the next look carries on from there. After an error, what wasn't stored is read again.
    pub fn collect<E>(
        &mut self,
        scope: Scope<'_>,
        mut hand_over: impl FnMut(Collected) -> Result<(), E>,
    ) -> Result<Vec<Failure>, CollectError<E>> {
        let result = self.collect_and_store(scope, &mut hand_over);
        self.progress.set(None);
        if let Err(error) = &result {
            self.links = links_of(&self.items);
            if matches!(error, CollectError::Unreachable(_)) {
                self.resolver = None;
            }
        }
        result
    }

    pub(crate) fn progress(&self) -> &Progress {
        &self.progress
    }

    pub(crate) fn check(&self) -> Result<(), UnreachableSource> {
        self.disk.check()
    }

    pub(crate) fn watched(&self) -> Watched {
        Watched::new(self.disk.clone())
    }

    pub(crate) fn path_of(&self, item: &str) -> PathBuf {
        self.disk.open_path(item)
    }

    /// Everything that couldn't be read the last time it was looked at.
    pub(crate) fn failures(&self) -> Vec<Failure> {
        let failing = self.failing.iter().map(|(path, error)| Failure {
            path: path.clone(),
            error: *error,
        });
        failing.collect()
    }

    /// Where to look again for what [`Self::failures`] names.
    pub(crate) fn failing(&self) -> Vec<PathBuf> {
        let failures = self.failures().into_iter();
        failures.map(|failure| self.disk.open_path(&failure.item())).collect()
    }

    /// Files in the folders of sessions that nobody reads, without those that are known to be of no use. New ones outside
    /// the folders of subagents are only found by the first look at everything.
    pub fn unread_files(&self) -> impl Iterator<Item = &str> {
        self.unread.iter().flatten().map(String::as_str)
    }

    fn collect_and_store<E>(
        &mut self,
        scope: Scope<'_>,
        hand_over: &mut impl FnMut(Collected) -> Result<(), E>,
    ) -> Result<Vec<Failure>, CollectError<E>> {
        self.disk.check()?;
        self.lists_open_files_exactly = self.disk.volume()?.lists_open_files_exactly;
        if self.resolver.is_none() {
            self.resolver = Some(Resolver::new(self.disk.root(), WORKTREE_FOLDER)?);
        }
        let Plan {
            tasks,
            gone,
            mut failures,
            unread,
            retried,
        } = self.plan(scope);
        if matches!(scope, Scope::Everything) || self.unread.is_some() {
            self.unread = Some(unread);
        }
        if !gone.is_empty() {
            hand_over(Collected::Gone(gone.clone())).map_err(CollectError::HandOver)?;
            for path in gone {
                if let Some(known) = self.items.get_mut(&path) {
                    known.is_expired = true;
                }
            }
        }
        self.progress.set(Some(Remaining {
            files: tasks.len() as u64,
            bytes: tasks.iter().map(|task| task.bytes).sum(),
        }));
        let result = self.read_all(&tasks, &mut failures, hand_over);
        if result.is_ok() {
            for path in &retried {
                if !failures.iter().any(|failure| failure.path == *path) {
                    self.failing.remove(path);
                }
            }
        }
        let failing = failures.iter().map(|failure| (failure.path.clone(), failure.error));
        self.failing.extend(failing);
        result.map(|()| failures)
    }

    fn plan(&self, scope: Scope<'_>) -> Plan {
        let mut scan = Scan::new(&self.disk);
        let mut exact_since = Timestamp::MIN;
        match scope {
            Scope::Everything => {
                scan.find_everything();
                if self.unread.is_none() {
                    scan.find_unread_outside_subagents();
                }
            }
            Scope::ChangedSince(since) => {
                exact_since = since;
                let changed = self.items.iter().filter(|(_, known)| {
                    let checkpoint = known.checkpoint.as_ref();
                    checkpoint.is_some_and(|checkpoint| checkpoint.file.modified_at >= since)
                });
                scan.find_changed_since(since, changed.map(|(path, _)| path.as_str()));
            }
            Scope::Only(paths) => {
                for path in paths.iter().filter_map(|path| self.disk.relative(path)) {
                    scan.find_at(&path, |path| self.items.contains_key(path));
                }
            }
            Scope::Session(id) => scan.find_session(id, self.items.keys().map(String::as_str)),
        }
        let mut gone = Vec::new();
        for (path, known) in &self.items {
            if !known.is_expired && scan.should_have_found(path) && scan.has_gone(path) {
                gone.push(path.clone());
            }
        }
        let mut unread = mem::take(&mut scan.unread);
        for path in self.unread.iter().flatten() {
            if !matches!(scope, Scope::Everything) || !scan.has_gone(path) {
                unread.insert(path.clone());
            }
        }
        let mut tasks = Vec::new();
        for (path, found) in &scan.transcripts {
            if let Some(transcript) = Transcript::at(path)
                && self.has_changed(path, found, exact_since)
            {
                let known = self.items.get(path).cloned();
                tasks.push(Task {
                    path: path.clone(),
                    transcript,
                    modified_at: found.file.modified_at,
                    bytes: known
                        .as_ref()
                        .map_or(found.file.size, |known| known.unread_bytes(found.file.size)),
                    known,
                });
            }
        }
        tasks.sort_by_key(|task| Reverse(task.modified_at));
        Plan {
            tasks,
            gone,
            unread,
            retried: self
                .failing
                .keys()
                .filter(|path| scan.has_covered(path))
                .cloned()
                .collect(),
            failures: scan.failures,
        }
    }

    fn has_changed(&self, path: &str, found: &Found, exact_since: Timestamp) -> bool {
        let Some(known) = self.items.get(path) else {
            return true;
        };
        let Some(checkpoint) = known
            .checkpoint
            .as_ref()
            .filter(|_| !known.is_expired && !known.read_again)
        else {
            return true;
        };
        checkpoint.parser_version < PARSER_VERSION
            || found.file != checkpoint.file
            || (found.metadata.is_some() && found.metadata != checkpoint.metadata)
            || (!self.lists_open_files_exactly
                && found.file.modified_at >= exact_since
                && self.disk.stamp(path).ok() != Some(checkpoint.file))
    }

    fn read_all<E>(
        &mut self,
        tasks: &[Task],
        failures: &mut Vec<Failure>,
        hand_over: &mut impl FnMut(Collected) -> Result<(), E>,
    ) -> Result<(), CollectError<E>> {
        if tasks.is_empty() {
            return Ok(());
        }
        let now = jiff::Timestamp::try_from(SystemTime::now()).map_or(0, |now| now.as_millisecond());
        let readers = thread::available_parallelism().map_or(1, usize::from);
        let readers = readers.min(MOST_READERS).min(tasks.len());
        let next = AtomicUsize::new(0);
        let disk = self.disk.clone();
        let (sender, outcomes) = mpsc::sync_channel(readers);
        thread::scope(|scope| {
            for _ in 0..readers {
                let (sender, next, disk) = (sender.clone(), &next, &disk);
                let read = move || {
                    while let Some(task) = tasks.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if sender.send((task, reader::read(disk, task, now))).is_err() {
                            break;
                        }
                    }
                };
                let reader = thread::Builder::new().name("reader".to_owned());
                reader.spawn_scoped(scope, read).map_err(CollectError::Thread)?;
            }
            drop(sender);
            // Taking the receiver along stops the readers as soon as this returns.
            self.store_all(outcomes, failures, hand_over)
        })
    }

    fn store_all<E>(
        &mut self,
        outcomes: Receiver<(&Task, io::Result<Outcome>)>,
        failures: &mut Vec<Failure>,
        hand_over: &mut impl FnMut(Collected) -> Result<(), E>,
    ) -> Result<(), CollectError<E>> {
        while let Ok(first) = outcomes.recv() {
            let mut items = Vec::new();
            let mut read = Vec::new();
            let mut facts = 0;
            let mut done = Remaining::default();
            let mut reachable = Ok(());
            for (task, outcome) in iter::once(first).chain(outcomes.try_iter()) {
                let path = &task.path;
                done.files += 1;
                done.bytes += task.bytes;
                let outcome = match outcome {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        // One that has just been deleted is noticed by the next look at its folder.
                        if error.kind() != ErrorKind::NotFound {
                            failures.push(Failure {
                                path: path.clone(),
                                error: kind_of(&error),
                            });
                        }
                        reachable = self.disk.check();
                        if reachable.is_err() {
                            break;
                        }
                        continue;
                    }
                };
                if let Some(error) = outcome.metadata_failure {
                    failures.push(Failure {
                        path: transcript::metadata_of(path),
                        error,
                    });
                }
                let Some(reading) = outcome.reading else {
                    let known = self.items.get_mut(path).and_then(|known| known.checkpoint.as_mut());
                    if let Some(checkpoint) = known {
                        checkpoint.file = outcome.file;
                    }
                    continue;
                };
                let (item, known) = self.complete(&task.transcript, *reading);
                let batch = &item.batch;
                facts += batch.messages.len() + batch.client_requests.len() + batch.tool_results.len();
                items.push(item);
                read.push((path.clone(), known));
                if facts >= MOST_FACTS {
                    break;
                }
            }
            if !items.is_empty() {
                hand_over(Collected::Read(items)).map_err(CollectError::HandOver)?;
                self.items.extend(read);
            }
            self.progress.subtract(done);
            reachable?;
        }
        Ok(())
    }

    /// Adds what can't be found out from the transcript alone.
    fn complete(&mut self, transcript: &Transcript, mut reading: Reading) -> (Item, Known) {
        self.links.link(transcript, &mut reading);
        let Reading {
            mut batch,
            checkpoint,
            report,
            finished_at,
            prompted_at,
            launches,
            ..
        } = reading;
        batch.source.clone_from(&self.source);
        if let Some(resolver) = &mut self.resolver {
            resolver.resolve(&mut batch);
        }
        let metadata = checkpoint.metadata.map(|metadata| metadata.modified_at);
        let modified_at = checkpoint.file.modified_at.max(metadata.unwrap_or(Timestamp::MIN));
        let known = Known {
            reading: batch.reading,
            is_expired: false,
            read_again: false,
            checkpoint: Some(checkpoint),
        };
        let item = Item {
            batch,
            report,
            modified_at,
            finished: finished_at.map(|at| Finished {
                thread: transcript.thread.clone(),
                at,
            }),
            prompted_at,
            launches,
        };
        (item, known)
    }
}

fn links_of(items: &BTreeMap<String, Known>) -> Links {
    Links::of(
        items
            .iter()
            .filter_map(|(path, known)| Some((path.as_str(), known.checkpoint.as_ref()?))),
    )
}
