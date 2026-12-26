use std::{
    env,
    ffi::OsString,
    path::{self, Path, PathBuf},
};

use super::{DataFolder, FolderError, Folders};

/// What decides which folders are used, until they have been saved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    pub lustrum_home: Option<PathBuf>,
    pub user_home: Option<PathBuf>,
    pub xdg_config_home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
}

impl Environment {
    /// A debug build must be told which folder to use, so that it can't touch an installed copy.
    pub fn read() -> Result<Self, FolderError> {
        Self::from_variables(|name| env::var_os(name), env::home_dir())?.allowed_for(cfg!(debug_assertions))
    }

    pub(super) fn from_variables(
        value: impl Fn(&str) -> Option<OsString>,
        user_home: Option<PathBuf>,
    ) -> Result<Self, FolderError> {
        let folder = |name| value(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let lustrum_home = folder("LUSTRUM_HOME").map(path::absolute).transpose();
        Ok(Self {
            lustrum_home: lustrum_home.map_err(FolderError::HomeUnusable)?,
            user_home,
            xdg_config_home: folder("XDG_CONFIG_HOME"),
            xdg_data_home: folder("XDG_DATA_HOME"),
            claude_config_dir: folder("CLAUDE_CONFIG_DIR"),
        })
    }

    pub(super) fn allowed_for(self, is_debug_build: bool) -> Result<Self, FolderError> {
        if is_debug_build && self.lustrum_home.is_none() {
            return Err(FolderError::HomeNotSet);
        }
        Ok(self)
    }

    pub fn default_source(&self) -> Result<PathBuf, FolderError> {
        match &self.claude_config_dir {
            Some(folder) if folder.is_absolute() => Ok(folder.clone()),
            Some(_) => Err(FolderError::RelativeClaudeFolder),
            None => Ok(self.user_home()?.join(".claude")),
        }
    }

    pub(super) fn folders(&self) -> Result<Folders, FolderError> {
        let default_source = self.default_source()?;
        let (config, data) = match &self.lustrum_home {
            Some(home) => (home.clone(), home.join("data")),
            None => (
                self.xdg_folder(self.xdg_config_home.as_deref(), &[".config"])?,
                self.xdg_folder(self.xdg_data_home.as_deref(), &[".local", "share"])?,
            ),
        };
        Ok(Folders {
            config,
            data: DataFolder(data),
            default_source,
        })
    }

    /// Every folder that Lustrum chooses by itself is in here.
    pub(super) fn base(&self) -> Result<&Path, FolderError> {
        self.lustrum_home.as_deref().map_or_else(|| self.user_home(), Ok)
    }

    /// No other variable may move it, because the service and its clients must always find each other there.
    pub(super) fn state_folder(&self) -> Result<PathBuf, FolderError> {
        match &self.lustrum_home {
            Some(home) => Ok(home.join("state")),
            None => self.xdg_folder(None, &[".local", "state"]),
        }
    }

    /// The XDG specification says that a relative path must be ignored.
    fn xdg_folder(&self, configured: Option<&Path>, usual: &[&str]) -> Result<PathBuf, FolderError> {
        let mut folder = match configured.filter(|folder| folder.is_absolute()) {
            Some(folder) => folder.to_owned(),
            None => {
                let mut folder = self.user_home()?.to_owned();
                folder.extend(usual);
                folder
            }
        };
        folder.push("lustrum");
        Ok(folder)
    }

    fn user_home(&self) -> Result<&Path, FolderError> {
        let home = self.user_home.as_deref().filter(|home| home.is_absolute());
        home.ok_or(FolderError::UserHomeUnknown)
    }
}
