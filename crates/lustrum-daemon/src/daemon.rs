use std::{io, path::PathBuf};

use lustrum_store::{OpenError, Store};

use crate::{Claim, Limits, Supervisor};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StartError {
    #[error(transparent)]
    Database(#[from] OpenError),
    #[error("the analytics worker could not be supervised: {0}")]
    Supervisor(#[source] io::Error),
}

/// The only process that may write to the data folder, for as long as this exists.
// Fields are dropped in this order: the claim must outlast everything that uses the folder.
#[derive(Debug)]
pub struct Daemon {
    pub analytics: Supervisor,
    pub store: Store,
    _claim: Claim,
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
            analytics,
            store,
            _claim: claim,
        })
    }
}
