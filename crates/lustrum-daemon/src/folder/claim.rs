use std::{
    fs::{self, File, TryLockError},
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{DataFolder, Environment, FolderError, Folders};
use crate::platform;

/// The right to use Lustrum's folders, which one process has at a time, for as long as this exists.
#[derive(Debug)]
pub struct Claim {
    pub folders: Folders,
    pub(crate) state: PathBuf,
    pub(crate) had_saved_folders: bool,
    /// The one of the state folder is released last, because whoever gets it expects to get the other one too.
    _locks: [File; 2],
}

impl Claim {
    /// The folders are those of the first start, whatever `environment` says now. Only `LUSTRUM_HOME` leads to others.
    pub fn take(environment: &Environment) -> Result<Self, FolderError> {
        let state = environment.home.state_folder()?;
        // Two starts at the same moment could otherwise save different folders.
        let state_lock = lock(&state, "lustrumd.lock").map_err(FolderError::State)?;
        let state_lock = state_lock.ok_or(FolderError::AlreadyRunning)?;
        let saved_folders = SavedFolders::new(environment.home.base()?, &state);
        let saved = saved_folders.read()?;
        let had_saved_folders = saved.is_some();
        let folders = match saved {
            Some(folders) => folders,
            None => {
                let folders = environment.folders()?;
                saved_folders.replace(&folders)?;
                folders
            }
        };
        // Another state folder can lead to the same database. Both folders can also be the same one, so the locks need
        // different names.
        let data_lock = lock(folders.data.path(), "data.lock").map_err(FolderError::Data)?;
        let data_lock = data_lock.ok_or(FolderError::DataInUse)?;
        Ok(Self {
            folders,
            state,
            had_saved_folders,
            _locks: [data_lock, state_lock],
        })
    }
}

/// `None` means that another process holds the lock.
fn lock(folder: &Path, name: &str) -> io::Result<Option<File>> {
    platform::create_private_folder(folder)?;
    let lock = File::create(folder.join(name))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Only used while the lock is held.
pub(super) struct SavedFolders {
    file: PathBuf,
    /// Folders in here are saved relative to it, so that a moved or copied one never leads back to the old one.
    base: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Content {
    config: PathBuf,
    data: PathBuf,
    default_source: PathBuf,
}

impl SavedFolders {
    pub(super) fn new(base: &Path, state: &Path) -> Self {
        Self {
            file: state.join("folders.toml"),
            base: base.to_owned(),
        }
    }

    pub(super) fn read(&self) -> Result<Option<Folders>, FolderError> {
        let text = match fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) if error.kind() == ErrorKind::InvalidData => return Err(FolderError::SavedFoldersDamaged),
            Err(error) => return Err(FolderError::State(error)),
        };
        // The parser's own message can quote a path.
        let content: Content = toml::from_str(&text).map_err(|_| FolderError::SavedFoldersDamaged)?;
        let absolute = |folder: PathBuf| self.base.join(folder).components().collect();
        Ok(Some(Folders {
            config: absolute(content.config),
            data: DataFolder(absolute(content.data)),
            default_source: absolute(content.default_source),
        }))
    }

    /// The file is always whole, even if this is cut short.
    pub(super) fn replace(&self, folders: &Folders) -> Result<(), FolderError> {
        let relative = |folder: &Path| folder.strip_prefix(&self.base).unwrap_or(folder).to_owned();
        let content = Content {
            config: relative(&folders.config),
            data: relative(folders.data.path()),
            default_source: relative(&folders.default_source),
        };
        let text = toml::to_string(&content).map_err(|_| FolderError::NotUnicode)?;
        let new = self.file.with_added_extension("new");
        File::create(&new)
            .and_then(|mut file| {
                file.write_all(text.as_bytes())?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&new, &self.file))
            .map_err(FolderError::State)
    }
}
