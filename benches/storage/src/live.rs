use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use lustrum_daemon::DataFolder;
use lustrum_dataset::{Live, Spec};
use lustrum_store::Store;

use crate::{dataset, error::Error, events, output::Timings};

const TIME_BETWEEN_COMMITS: Duration = Duration::from_millis(50);

/// Commits what running sessions would add, 20 times a second.
pub struct Writer {
    store: Store,
    batches: Live,
    log: PathBuf,
}

#[derive(Default)]
pub struct Commits {
    pub times: Timings,
    /// A message that was read in two parts counts twice.
    pub events: u64,
    pub largest_log: u64,
    pub elapsed: Duration,
}

impl Commits {
    pub fn extend(&mut self, other: Self) {
        self.times.extend(other.times);
        self.events += other.events;
        self.largest_log = self.largest_log.max(other.largest_log);
        self.elapsed += other.elapsed;
    }
}

pub struct NewCommits(Receiver<()>);

impl NewCommits {
    /// Waits for the next commit, so that there is something to catch up on.
    pub fn wait(&self) -> Result<(), Error> {
        while self.0.try_recv().is_ok() {}
        self.0
            .recv()
            .map_err(|_| Error::Unexpected("nothing is being committed any more"))
    }
}

impl Writer {
    pub fn start(folder: &DataFolder, spec: Spec) -> Result<Self, Error> {
        Ok(Self {
            store: Store::open(folder.database())?,
            batches: lustrum_dataset::live(spec),
            log: dataset::sqlite_file(&folder.database(), "-wal"),
        })
    }

    pub fn during<T>(&mut self, work: impl FnOnce(&NewCommits) -> Result<T, Error>) -> Result<(T, Commits), Error> {
        let is_done = &AtomicBool::new(false);
        thread::scope(|scope| {
            let (committed, commits) = mpsc::channel();
            let committing = scope.spawn(move || self.commit_until(is_done, &committed));
            let result = work(&NewCommits(commits));
            is_done.store(true, Ordering::Relaxed);
            let commits = committing
                .join()
                .map_err(|_| Error::Unexpected("the thread that commits panicked"))??;
            Ok((result?, commits))
        })
    }

    fn commit_until(&mut self, is_done: &AtomicBool, committed: &Sender<()>) -> Result<Commits, Error> {
        let started = Instant::now();
        let mut next = started;
        let mut commits = Commits::default();
        while !is_done.load(Ordering::Relaxed) {
            let Some(batch) = self.batches.next() else {
                return Err(Error::Unexpected("the live batches ran out"));
            };
            thread::sleep(next.saturating_duration_since(Instant::now()));
            let applying = Instant::now();
            next = applying + TIME_BETWEEN_COMMITS;
            self.store.apply(&batch)?;
            commits.times.add(applying.elapsed());
            commits.events += events::of_batch(&batch);
            let _ = committed.send(());
            commits.largest_log = commits.largest_log.max(fs::metadata(&self.log)?.len());
        }
        commits.elapsed = started.elapsed();
        Ok(commits)
    }
}
