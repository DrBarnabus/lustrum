use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc::RecvTimeoutError},
    time::{Duration, Instant},
};

use lustrum_model::{
    FindSessionsRequest, FoundSession, ListedPrice, PricesRequest, Project, SessionDetail, SessionRequest,
};
use lustrum_protocol::{Freshness, RequestError};
use lustrum_store::{ReadError, ReadOnlyStore, Snapshot};

use super::ChangeFeed;
use crate::collecting::{Canceller, SyncNews, Syncer, Syncing};

/// How long an answer waits for a sync. Reading what is new takes far less, unless files are being imported or their
/// source hangs.
const SYNC_LIMIT: Duration = Duration::from_secs(2);

type SharedStore = Arc<Mutex<Option<ReadOnlyStore>>>;

/// The database, open for requests that need no analytics until this is dropped.
#[derive(Debug)]
pub struct Lookups(SharedStore);

impl Lookups {
    pub fn new(store: ReadOnlyStore) -> Self {
        Self(Arc::new(Mutex::new(Some(store))))
    }

    pub fn desk(&self, syncer: Syncer, changes: Arc<ChangeFeed>) -> Desk {
        Desk {
            store: Arc::clone(&self.0),
            syncer,
            changes,
        }
    }
}

impl Drop for Lookups {
    fn drop(&mut self) {
        *lock(&self.0) = None;
    }
}

/// Answers requests from the database, on the thread that asks. One is read at a time, because sessions can be large.
#[derive(Debug, Clone)]
pub struct Desk {
    store: SharedStore,
    syncer: Syncer,
    changes: Arc<ChangeFeed>,
}

impl Desk {
    /// Asks for a sync, unless the request doesn't.
    pub fn begin(&self, request: &SessionRequest) -> Option<(Syncing, Canceller)> {
        request.sync.then(|| self.syncer.sync(&request.id))
    }

    /// `syncing` is what [`Self::begin`] returned. `is_wanted` is asked once the session could be read.
    pub fn session(
        &self,
        request: &SessionRequest,
        syncing: Option<Syncing>,
        is_wanted: impl FnOnce() -> bool,
    ) -> Result<(Box<SessionDetail>, Freshness), RequestError> {
        let is_done = match &syncing {
            Some(syncing) => Some(self.wait_for(syncing, request)?),
            None => None,
        };
        self.read(|store| {
            let was_importing = self.changes.freshness().is_importing;
            if !is_wanted() {
                return Ok(Err(RequestError::Superseded));
            }
            let snapshot = store.snapshot()?;
            let id = snapshot.find_session(&request.id, request.agent_type.as_deref())?;
            // Not before the snapshot was read, because that can already have a part of what a new source has.
            let is_outdated = syncing.as_ref().is_some_and(Syncing::is_outdated);
            let is_synced = is_done.map(|is_done| is_done && !is_outdated);
            let Some(id) = id else {
                let may_exist = is_synced.map_or(was_importing, |is_synced| !is_synced);
                return Ok(Err(if may_exist {
                    RequestError::SessionNotReadYet
                } else {
                    RequestError::UnknownSession
                }));
            };
            let session = SessionDetail {
                is_synced,
                ..snapshot.session(id)?
            };
            Ok(Ok((Box::new(session), self.freshness_of(&snapshot, was_importing))))
        })?
    }

    /// `is_wanted` is asked once the database could be read.
    pub fn prices(
        &self,
        request: PricesRequest,
        is_wanted: impl FnOnce() -> bool,
    ) -> Result<(Vec<ListedPrice>, Freshness), RequestError> {
        self.look_up(is_wanted, |snapshot| snapshot.prices(request.now))
    }

    /// `is_wanted` is asked once the database could be read.
    pub fn find_sessions(
        &self,
        request: &FindSessionsRequest,
        is_wanted: impl FnOnce() -> bool,
    ) -> Result<(Vec<FoundSession>, Freshness), RequestError> {
        self.look_up(is_wanted, |snapshot| snapshot.find_sessions(request))
    }

    /// `is_wanted` is asked once the database could be read.
    pub fn projects(&self, is_wanted: impl FnOnce() -> bool) -> Result<(Vec<Project>, Freshness), RequestError> {
        self.look_up(is_wanted, |snapshot| snapshot.projects())
    }

    fn look_up<T>(
        &self,
        is_wanted: impl FnOnce() -> bool,
        look_up: impl FnOnce(&Snapshot<'_>) -> Result<T, ReadError>,
    ) -> Result<(T, Freshness), RequestError> {
        self.read(|store| {
            let was_importing = self.changes.freshness().is_importing;
            if !is_wanted() {
                return Ok(Err(RequestError::Superseded));
            }
            let snapshot = store.snapshot()?;
            let found = look_up(&snapshot)?;
            Ok(Ok((found, self.freshness_of(&snapshot, was_importing))))
        })?
    }

    fn freshness_of(&self, snapshot: &Snapshot<'_>, was_importing: bool) -> Freshness {
        Freshness {
            changed_at: snapshot.changed_at(),
            is_importing: was_importing || self.changes.freshness().is_importing,
        }
    }

    /// Returns whether every followed source that has the session was read in time, or all of them if none has it.
    fn wait_for(&self, syncing: &Syncing, request: &SessionRequest) -> Result<bool, RequestError> {
        let deadline = Instant::now() + SYNC_LIMIT;
        let mut followed = None;
        let mut unsettled = BTreeSet::new();
        let mut done = BTreeSet::new();
        loop {
            match syncing.next(deadline) {
                Ok(SyncNews::Begun {
                    sources,
                    unsettled: some,
                }) => (followed, unsettled) = (Some(sources), some),
                Ok(SyncNews::Done { source }) => {
                    done.insert(source);
                    let mut holders = self.sources_of(request)?;
                    holders.retain(|holder, has_it| {
                        let is_followed = followed.as_ref().is_some_and(|followed| followed.contains(holder));
                        is_followed && (*has_it || unsettled.contains(holder))
                    });
                    if !holders.is_empty() && holders.keys().all(|holder| done.contains(holder)) {
                        return Ok(true);
                    }
                }
                Ok(SyncNews::Cancelled) => return Err(RequestError::Superseded),
                Err(RecvTimeoutError::Disconnected) => return Ok(followed == Some(done)),
                Err(RecvTimeoutError::Timeout) => return Ok(false),
            }
        }
    }

    fn sources_of(&self, request: &SessionRequest) -> Result<BTreeMap<String, bool>, RequestError> {
        self.read(|store| {
            let snapshot = store.snapshot()?;
            match snapshot.find_session(&request.id, request.agent_type.as_deref())? {
                Some(id) => snapshot.sources_of_session(id),
                None => Ok(BTreeMap::new()),
            }
        })
    }

    fn read<T>(&self, read: impl FnOnce(&mut ReadOnlyStore) -> Result<T, ReadError>) -> Result<T, RequestError> {
        let mut store = lock(&self.store);
        read(store.as_mut().ok_or(RequestError::Stopping)?).map_err(|error| match error {
            ReadError::TotalTooLarge => RequestError::TotalTooLarge,
            error => {
                tracing::error!("an answer could not be read from the database: {error}");
                RequestError::DatabaseFailed
            }
        })
    }
}

fn lock(store: &SharedStore) -> MutexGuard<'_, Option<ReadOnlyStore>> {
    store.lock().unwrap_or_else(PoisonError::into_inner)
}
