use std::{
    fs::{File, TryLockError},
    io,
    path::PathBuf,
};

use lustrum_store::{OpenError, Store};

use crate::{DataFolder, HomeNotSet, Limits, Supervisor, platform};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StartError {
    #[error(transparent)]
    HomeNotSet(#[from] HomeNotSet),
    #[error("lustrumd is already running for this data folder")]
    AlreadyRunning,
    #[error("the data folder could not be prepared: {0}")]
    Folder(#[source] io::Error),
    #[error(transparent)]
    Database(#[from] OpenError),
    #[error("the analytics worker could not be supervised: {0}")]
    Supervisor(#[source] io::Error),
}

/// The only process that may write to a data folder, for as long as this exists.
// Fields are dropped in this order: the lock must outlast everything that uses the folder.
#[derive(Debug)]
pub struct Daemon {
    pub analytics: Supervisor,
    pub store: Store,
    _lock: File,
}

impl Daemon {
    pub fn start(folder: &DataFolder, worker_program: PathBuf, limits: Limits) -> Result<Self, StartError> {
        platform::create_private_folder(folder.path()).map_err(StartError::Folder)?;
        let lock = lock(folder)?;
        let store = Store::open(folder.database())?;
        let analytics = Supervisor::start(worker_program, folder.clone(), limits).map_err(StartError::Supervisor)?;
        Ok(Self {
            analytics,
            store,
            _lock: lock,
        })
    }
}

fn lock(folder: &DataFolder) -> Result<File, StartError> {
    let lock = File::create(folder.lock()).map_err(StartError::Folder)?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(TryLockError::WouldBlock) => Err(StartError::AlreadyRunning),
        Err(TryLockError::Error(error)) => Err(StartError::Folder(error)),
    }
}
