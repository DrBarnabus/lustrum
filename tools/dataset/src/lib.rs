//! A synthetic dataset of coding-agent sessions, and a stream of batches that carries it on. Every name, path, title
//! and ID in it is made up. The same [`Spec`] always gives the same batches.

mod calls;
mod client_requests;
mod ids;
mod live;
mod names;
mod plan;
mod prices;
mod project;
mod proportions;
mod sample;
mod session;
mod tally;
#[cfg(test)]
mod tests;
mod thread;

use std::{collections::BTreeMap, fs::File, io, path::Path};

use lustrum_model::{Batch, Price, PriceOrigin, Source, SourceMode, SourceState, Timestamp};
use lustrum_store::{OpenError, Store, WriteError};

pub use live::Live;
pub use tally::{Comparison, Summary, Tally};

use crate::{plan::Plan, project::LOCAL_SOURCE, project::SECOND_SOURCE, session::Item};

const DAY_MS: i64 = 86_400_000;
/// Longer than any session lasts.
const WINDOW_MS: i64 = 7 * DAY_MS;
const BATCHES_IN_A_COMMIT: usize = 100;

pub const DEFAULT_EVENTS: u64 = 2_000_000;
/// The start of 2027, in UTC.
pub const DEFAULT_END: Timestamp = 1_798_761_600_000;

/// What to generate. An event is one message or one tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spec {
    pub seed: u64,
    pub events: u64,
    /// Nothing in the dataset happens after this.
    pub end: Timestamp,
}

impl Spec {
    pub fn new(seed: u64, events: u64) -> Self {
        Self {
            seed,
            events,
            end: DEFAULT_END,
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("the database file could not be created")]
    Create(#[source] io::Error),
    #[error("the database could not be opened")]
    Open(#[from] OpenError),
    #[error("the database could not be written")]
    Write(#[from] WriteError),
}

pub fn sources() -> [Source; 2] {
    [
        (LOCAL_SOURCE, "C:\\Users\\sam\\.claude"),
        (SECOND_SOURCE, "\\\\wsl.localhost\\devbox\\home\\sam\\.claude"),
    ]
    .map(|(name, path)| Source {
        name: name.to_owned(),
        path: path.to_owned(),
        agent_type: "claude-code".to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Online,
    })
}

pub fn prices(spec: &Spec) -> Vec<Price> {
    prices::prices(spec.end)
}

/// The dataset's batches in the order a first import would store them: the newest file first, and each file from its
/// start.
pub fn batches(spec: Spec) -> Batches {
    Batches {
        plan: Plan::new(&spec),
        spec,
        next_session: 0,
        waiting: BTreeMap::new(),
        files: 0,
        current: Vec::new().into_iter(),
    }
}

pub struct Batches {
    spec: Spec,
    plan: Plan,
    next_session: u64,
    /// Built but not yet certain to be the newest left, by time of last change.
    waiting: BTreeMap<(Timestamp, u64), Item>,
    files: u64,
    current: std::vec::IntoIter<Batch>,
}

impl Iterator for Batches {
    type Item = Batch;

    fn next(&mut self) -> Option<Batch> {
        loop {
            if let Some(batch) = self.current.next() {
                return Some(batch);
            }
            let upcoming = self.plan.session(self.next_session);
            let is_newest_left = self.waiting.last_key_value().is_some_and(|(&(modified, _), _)| {
                upcoming.as_ref().is_none_or(|(_, start)| modified >= start + WINDOW_MS)
            });
            if is_newest_left {
                let (_, item) = self.waiting.pop_last()?;
                self.current = item.batches.into_iter();
                continue;
            }
            let (shape, start) = upcoming?;
            for item in session::build(&self.spec, self.next_session, &shape, start).items {
                self.files += 1;
                self.waiting.insert((item.modified, u64::MAX - self.files), item);
            }
            self.next_session += 1;
        }
    }
}

/// The batches that carry the dataset on once it is stored.
pub fn live(spec: Spec) -> Live {
    live::new(spec)
}

/// Stores the whole dataset, with its sources and prices.
pub fn load(store: &mut Store, spec: Spec) -> Result<Summary, Error> {
    store.replace_prices(PriceOrigin::Bundled, &prices(&spec))?;
    for source in sources() {
        store.register_source(&source)?;
    }
    let mut tally = Tally::default();
    let mut batches = batches(spec);
    loop {
        let commit: Vec<_> = batches.by_ref().take(BATCHES_IN_A_COMMIT).collect();
        if commit.is_empty() {
            break;
        }
        store.apply_all(&commit)?;
        commit.iter().for_each(|batch| tally.add(batch));
    }
    Ok(tally.summary())
}

/// Writes the dataset to a new database, and leaves any existing file alone.
pub fn write(path: &Path, spec: Spec) -> Result<Summary, Error> {
    File::create_new(path).map_err(Error::Create)?;
    load(&mut Store::open(path)?, spec)
}
