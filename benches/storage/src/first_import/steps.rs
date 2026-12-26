//! The steps of a first import, each measured together with those before it, because they overlap.

use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

use lustrum_collect::claude_code::{BUFFER_LENGTH, Collected, MOST_READERS};
use lustrum_model::{PriceOrigin, Source, SourceState};
use lustrum_prices::PriceFile;
use lustrum_store::Store;

use super::{
    interruption::Interruption,
    transcripts::{self, Transcripts},
};
use crate::{dataset::empty_folder, error::Error, memory};

#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub time: Duration,
    pub processor_time: Duration,
}

impl Step {
    fn of<T>(work: impl FnOnce() -> Result<T, Error>) -> Result<Self, Error> {
        let processor_time = memory::processor_time_so_far()?;
        let started = Instant::now();
        work()?;
        let time = started.elapsed();
        Ok(Self {
            time,
            processor_time: memory::processor_time_so_far()?.saturating_sub(processor_time),
        })
    }
}

pub fn read(transcripts: &Transcripts, interruption: &Interruption) -> Result<Step, Error> {
    Step::of(|| {
        let Amount { read, gone } = read_all(transcripts, interruption)?;
        if read + gone == transcripts.size() {
            Ok(())
        } else {
            Err(Error::Unexpected(
                "the transcripts didn't hold as much when they were read as when they were found",
            ))
        }
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Amount {
    pub read: u64,
    /// In files that have been deleted since they were found.
    pub gone: u64,
}

/// Shares the files among as many threads as the collector does.
pub fn read_all(transcripts: &Transcripts, interruption: &Interruption) -> Result<Amount, Error> {
    let transcripts = transcripts.all();
    let readers = thread::available_parallelism()?.get();
    let readers = readers.min(MOST_READERS).min(transcripts.len());
    let next = AtomicUsize::new(0);
    let read = || {
        let mut buffer = vec![0; BUFFER_LENGTH];
        let mut amount = Amount::default();
        while let Some(transcript) = transcripts.get(next.fetch_add(1, Ordering::Relaxed)) {
            interruption.check()?;
            match transcript.read(&mut buffer)? {
                Some(length) => amount.read += length,
                None => amount.gone += transcript.size,
            }
        }
        Ok::<_, Error>(amount)
    };
    thread::scope(|scope| {
        let readers: Vec<_> = (0..readers).map(|_| scope.spawn(read)).collect();
        readers.into_iter().try_fold(Amount::default(), |all, reader| {
            let amount = reader
                .join()
                .map_err(|_| Error::Unexpected("a thread that reads panicked"))??;
            Ok(Amount {
                read: all.read + amount.read,
                gone: all.gone + amount.gone,
            })
        })
    })
}

pub fn read_and_parse(source: &Source, interruption: &Interruption) -> Result<Step, Error> {
    Step::of(|| transcripts::collect(source, interruption, |_| Ok(())))
}

pub struct Storing {
    pub step: Step,
    /// The part of the step in which something was being stored.
    pub commits: Duration,
}

pub fn read_parse_and_store(source: &Source, folder: &Path, interruption: &Interruption) -> Result<Storing, Error> {
    let mut store = Store::open(empty_folder(folder)?.join("import.db"))?;
    store.replace_prices(PriceOrigin::Bundled, &PriceFile::bundled()?.prices)?;
    store.register_source(&Source {
        state: SourceState::Online,
        ..source.clone()
    })?;
    let mut commits = Duration::ZERO;
    let step = Step::of(|| {
        transcripts::collect(source, interruption, |collected| {
            let started = Instant::now();
            if let Collected::Read(items) = collected {
                store.apply_all(items.iter().map(|item| &item.batch))?;
            }
            commits += started.elapsed();
            Ok(())
        })
    })?;
    Ok(Storing { step, commits })
}
