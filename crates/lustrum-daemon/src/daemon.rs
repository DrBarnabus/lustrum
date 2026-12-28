use std::{io, path::PathBuf, sync::Arc};

use lustrum_protocol::connection::ListenError;
use lustrum_store::{OpenError, ReadOnlyStore, Store, WriteError};

use crate::{
    Claim, Config, Inbox, Limits, Supervisor,
    server::{ChangeFeed, Connections, Listening, LiveFeed, Services, Sessions},
    status::StatusBoard,
};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StartError {
    #[error(transparent)]
    Database(#[from] OpenError),
    #[error("the analytics worker could not be supervised: {0}")]
    Supervisor(#[source] io::Error),
    #[error("the time of the latest change can't be read: {0}")]
    LastChange(#[from] WriteError),
    #[error(transparent)]
    Listen(#[from] ListenError),
}

/// The only process that may write to the data folder, for as long as this exists.
// Fields are dropped in this order: the claim must outlast everything that uses the folder. Clients are only let go of
// after it, because that is how they know that the service has stopped.
#[derive(Debug)]
pub struct Daemon {
    listening: Option<Listening>,
    pub analytics: Supervisor,
    sessions: Sessions,
    pub store: Store,
    pub(crate) claim: Claim,
    connections: Connections,
    pub(crate) changes: Arc<ChangeFeed>,
    pub(crate) live: Arc<LiveFeed>,
    pub(crate) status: Arc<StatusBoard>,
}

impl Daemon {
    pub fn start(claim: Claim, worker_program: PathBuf, limits: Limits) -> Result<Self, StartError> {
        let folder = &claim.folders.data;
        if claim.has_started_before && !folder.database().exists() {
            tracing::warn!(
                "an earlier start saved which folders it used, but its data folder has no database, so a new one is \
                 created. Either that start stopped too early to create one, or it has been moved or deleted since"
            );
        }
        let store = Store::open(folder.database())?;
        let sessions = Sessions::new(ReadOnlyStore::open(folder.database())?);
        let analytics = Supervisor::start(worker_program, folder.clone(), limits).map_err(StartError::Supervisor)?;
        let status = Arc::new(StatusBoard::new(&claim.state, &claim.folders, store.schema_version()?));
        Ok(Self {
            listening: None,
            analytics,
            sessions,
            store,
            claim,
            connections: Connections::default(),
            changes: Arc::default(),
            live: Arc::default(),
            status,
        })
    }

    /// Whatever clients ask for that isn't answered at once goes to the inbox, which [`Self::collect`] must then be given
    /// together with the same configuration.
    pub fn listen(&mut self, config: &Config, inbox: &Inbox) -> Result<(), StartError> {
        self.store.expire_other_sources(&config.source_names())?;
        self.status.configure(config);
        self.status.note_last_price_check(self.store.price_check()?);
        self.changes.tell(self.store.last_change()?, &self.status);
        let services = Services {
            analytics: self.analytics.asker(),
            changes: Arc::clone(&self.changes),
            live: Arc::clone(&self.live),
            status: Arc::clone(&self.status),
            rereader: inbox.rereader(),
            price_checker: inbox.price_checker(),
            sessions: self.sessions.desk(inbox.syncer(), Arc::clone(&self.changes)),
            stopper: inbox.stopper(),
        };
        self.listening = Some(Listening::start(&self.claim.state, &self.connections, services)?);
        Ok(())
    }
}
