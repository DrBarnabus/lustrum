use std::{
    fs::{self, File, TryLockError},
    io::{self, ErrorKind},
    ops::Not,
    path::{Path, PathBuf},
};

use lustrum_log::create_private_folder;
use serde::{Deserialize, Serialize};

use super::{DataFolder, Environment, FolderError, Folders};
use crate::platform;

const STATE_LOCK: &str = "lustrumd.lock";

/// The right to use Lustrum's folders, which one process has at a time, for as long as this exists.
#[derive(Debug)]
pub struct Claim {
    pub folders: Folders,
    pub(crate) state: PathBuf,
    pub(crate) has_started_before: bool,
    pub(crate) is_installed: bool,
    /// The one of the state folder is released last, because whoever gets it expects to get the other one too.
    _locks: [File; 2],
}

impl Claim {
    /// The folders are those of the first start, whatever `environment` says now. Only `LUSTRUM_HOME` leads to others.
    pub fn take(environment: &Environment) -> Result<Self, FolderError> {
        let state = environment.home.state_folder()?;
        // Two starts at the same moment could otherwise save different folders.
        let state_lock = lock(&state, STATE_LOCK).map_err(FolderError::State)?;
        let state_lock = state_lock.ok_or(FolderError::AlreadyRunning)?;
        let saved_folders = SavedFolders::new(environment.home.base()?, &state);
        let saved = saved_folders.read()?;
        let has_started_before = saved.as_ref().is_some_and(|saved| !saved.is_before_first_start);
        let folders = match saved {
            Some(saved) => saved.folders,
            None => environment.folders()?,
        };
        if !has_started_before {
            saved_folders.replace(&folders, false)?;
        }
        // Another state folder can lead to the same database. Both folders can also be the same one, so the locks need
        // different names.
        let data_lock = lock(folders.data.path(), "data.lock").map_err(FolderError::Data)?;
        let data_lock = data_lock.ok_or(FolderError::DataInUse)?;
        Ok(Self {
            folders,
            state,
            has_started_before,
            is_installed: environment.home.is_installed(),
            _locks: [data_lock, state_lock],
        })
    }
}

/// The folders of an environment, which are about to replace the ones that were saved before.
#[derive(Debug)]
pub struct NewFolders {
    pub folders: Folders,
    pub last: Option<Folders>,
    is_before_first_start: bool,
    file: SavedFolders,
    /// Not needed if nothing changes, so that a service which already uses these folders can go on.
    _lock: Option<File>,
}

impl NewFolders {
    pub fn of(environment: &Environment) -> Result<Self, FolderError> {
        let state = environment.home.state_folder()?;
        let file = SavedFolders::new(environment.home.base()?, &state);
        let folders = environment.folders()?;
        let mut saved = file.read()?;
        let mut state_lock = None;
        if saved.as_ref().map(|saved| &saved.folders) != Some(&folders) {
            state_lock = lock(&state, STATE_LOCK).map_err(FolderError::State)?;
            if state_lock.is_none() {
                return Err(FolderError::AlreadyRunning);
            }
            saved = file.read()?;
        }
        Ok(Self {
            folders,
            is_before_first_start: saved.as_ref().is_none_or(|saved| saved.is_before_first_start),
            last: saved.map(|saved| saved.folders),
            file,
            _lock: state_lock,
        })
    }

    pub fn save(&self) -> Result<(), FolderError> {
        if self.last.as_ref() == Some(&self.folders) {
            return Ok(());
        }
        self.file.replace(&self.folders, self.is_before_first_start)
    }
}

/// `None` means that another process holds the lock.
fn lock(folder: &Path, name: &str) -> io::Result<Option<File>> {
    create_private_folder(folder)?;
    let lock = File::create(folder.join(name))?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(lock)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

/// Only replaced while the lock is held.
#[derive(Debug)]
pub(super) struct SavedFolders {
    file: PathBuf,
    /// Folders in here are saved relative to it, so that a moved or copied one never leads back to the old one.
    base: PathBuf,
}

pub(super) struct Saved {
    folders: Folders,
    is_before_first_start: bool,
}

#[derive(Serialize, Deserialize)]
struct Content {
    config: PathBuf,
    data: PathBuf,
    default_source: PathBuf,
    #[serde(default, skip_serializing_if = "Not::not")]
    is_before_first_start: bool,
}

impl SavedFolders {
    pub(super) fn new(base: &Path, state: &Path) -> Self {
        Self {
            file: state.join("folders.toml"),
            base: base.to_owned(),
        }
    }

    pub(super) fn read(&self) -> Result<Option<Saved>, FolderError> {
        let text = match fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) if error.kind() == ErrorKind::InvalidData => return Err(FolderError::SavedFoldersDamaged),
            Err(error) => return Err(FolderError::State(error)),
        };
        // The parser's own message can quote a path.
        let content: Content = toml::from_str(&text).map_err(|_| FolderError::SavedFoldersDamaged)?;
        let absolute = |folder: PathBuf| self.base.join(folder).components().collect();
        Ok(Some(Saved {
            folders: Folders {
                config: absolute(content.config),
                data: DataFolder(absolute(content.data)),
                default_source: absolute(content.default_source),
            },
            is_before_first_start: content.is_before_first_start,
        }))
    }

    pub(super) fn replace(&self, folders: &Folders, is_before_first_start: bool) -> Result<(), FolderError> {
        let relative = |folder: &Path| folder.strip_prefix(&self.base).unwrap_or(folder).to_owned();
        let content = Content {
            config: relative(&folders.config),
            data: relative(folders.data.path()),
            default_source: relative(&folders.default_source),
            is_before_first_start,
        };
        let text = toml::to_string(&content).map_err(|_| FolderError::NotUnicode)?;
        platform::replace_file(&self.file, &text).map_err(FolderError::State)
    }
}
