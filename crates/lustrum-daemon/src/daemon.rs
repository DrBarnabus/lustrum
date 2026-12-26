use std::{io, path::PathBuf, sync::Arc};

use lustrum_protocol::connection::ListenError;
use lustrum_store::{OpenError, Store, WriteError};

use crate::{
    Claim, Limits, Stopper, Supervisor,
    server::{ChangeFeed, Connections, Listening, Services},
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
    pub store: Store,
    claim: Claim,
    connections: Connections,
    pub(crate) changes: Arc<ChangeFeed>,
}

impl Daemon {
    pub fn start(claim: Claim, worker_program: PathBuf, limits: Limits) -> Result<Self, StartError> {
        let folder = &claim.folders.data;
        if claim.had_saved_folders && !folder.database().exists() {
            tracing::warn!(
                "an earlier start saved which folders it used, but its data folder has no database, so a new one is \
                 created. Either that start stopped too early to create one, or it has been moved or deleted since"
            );
        }
        let store = Store::open(folder.database())?;
        let analytics = Supervisor::start(worker_program, folder.clone(), limits).map_err(StartError::Supervisor)?;
        Ok(Self {
            listening: None,
            analytics,
            store,
            claim,
            connections: Connections::default(),
            changes: Arc::default(),
        })
    }

    /// `stopper` is used when a client asks the service to stop.
    pub fn listen(&mut self, stopper: Stopper) -> Result<(), StartError> {
        self.changes.tell(self.store.last_change()?);
        let services = Services {
            analytics: self.analytics.asker(),
            changes: Arc::clone(&self.changes),
            stopper,
        };
        self.listening = Some(Listening::start(&self.claim.state, &self.connections, services)?);
        Ok(())
    }
}
