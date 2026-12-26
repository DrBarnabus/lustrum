use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

use lustrum_protocol::Home;

use super::{DataFolder, FolderError, Folders};

/// What decides which folders are used, until they have been saved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    pub home: Home,
    pub xdg_config_home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
}

impl Environment {
    /// Fails in a debug build that isn't told which home to use.
    pub fn read() -> Result<Self, FolderError> {
        Ok(Self::from_variables(Home::read()?, |name| env::var_os(name)))
    }

    pub(super) fn from_variables(home: Home, value: impl Fn(&str) -> Option<OsString>) -> Self {
        let folder = |name| value(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        Self {
            home,
            xdg_config_home: folder("XDG_CONFIG_HOME"),
            xdg_data_home: folder("XDG_DATA_HOME"),
            claude_config_dir: folder("CLAUDE_CONFIG_DIR"),
        }
    }

    pub fn default_source(&self) -> Result<PathBuf, FolderError> {
        match &self.claude_config_dir {
            Some(folder) if folder.is_absolute() => Ok(folder.clone()),
            Some(_) => Err(FolderError::RelativeClaudeFolder),
            None => Ok(self.home.user_folder()?.join(".claude")),
        }
    }

    pub(super) fn folders(&self) -> Result<Folders, FolderError> {
        let default_source = self.default_source()?;
        let (config, data) = match &self.home.lustrum {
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

    /// The XDG specification says that a relative path must be ignored.
    fn xdg_folder(&self, configured: Option<&Path>, usual: &[&str]) -> Result<PathBuf, FolderError> {
        let mut folder = match configured.filter(|folder| folder.is_absolute()) {
            Some(folder) => folder.to_owned(),
            None => {
                let mut folder = self.home.user_folder()?.to_owned();
                folder.extend(usual);
                folder
            }
        };
        folder.push("lustrum");
        Ok(folder)
    }
}
