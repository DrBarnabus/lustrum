use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use super::{Chosen, StateFolder};

pub const FILE_NAME: &str = "app-filter.json";
/// Goes up whenever an older app would misread the file.
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Kept<C> {
    version: u32,
    filter: C,
}

pub struct Keeper {
    state_folder: StateFolder,
    unwritten: Mutex<Option<Chosen>>,
    /// Lets one write at a time, so that the latest one wins.
    writing: Mutex<()>,
}

impl Keeper {
    pub fn new(state_folder: StateFolder) -> Self {
        Self {
            state_folder,
            unwritten: Mutex::default(),
            writing: Mutex::default(),
        }
    }

    /// `None` unless this version of the app understands all of it.
    pub fn read(&self) -> Option<Chosen> {
        let text = fs::read((self.state_folder)()?.join(FILE_NAME)).ok()?;
        let kept: Kept<Chosen> = serde_json::from_slice(&text).ok()?;
        (kept.version == VERSION).then_some(kept.filter)
    }

    /// Only remembers it, for the next [`write`](Self::write).
    pub fn keep(&self, chosen: Chosen) {
        *lock(&self.unwritten) = Some(chosen);
    }

    pub fn write(&self) {
        let _writing = lock(&self.writing);
        let Some(chosen) = lock(&self.unwritten).take() else {
            return;
        };
        if let Some(folder) = (self.state_folder)()
            && let Err(error) = replace_file(&folder, &chosen)
        {
            tracing::warn!("the filter can't be kept for the next start: {}", error.kind());
        }
    }
}

/// A folder that isn't there is an error, because it isn't for the filter to create it.
fn replace_file(folder: &Path, filter: &Chosen) -> io::Result<()> {
    let mut file = NamedTempFile::with_prefix_in(FILE_NAME, folder)?;
    let version = VERSION;
    serde_json::to_writer(&mut file, &Kept { version, filter })?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(folder.join(FILE_NAME))?;
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
