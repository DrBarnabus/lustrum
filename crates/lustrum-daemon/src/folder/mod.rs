mod claim;
mod environment;
#[cfg(test)]
mod tests;

use std::{
    io,
    path::{Path, PathBuf},
};

pub use claim::Claim;
pub use environment::Environment;

/// None of these quote a path, because they are logged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FolderError {
    #[error(
        "this is a development build, so LUSTRUM_HOME must be set to a folder for it to use. \
         It would otherwise use the folders of an installed Lustrum"
    )]
    HomeNotSet,
    #[error("the folder that LUSTRUM_HOME names can't be found: {0}")]
    HomeUnusable(#[source] io::Error),
    #[error("the user's home folder can't be found")]
    UserHomeUnknown,
    #[error("CLAUDE_CONFIG_DIR must be an absolute path")]
    RelativeClaudeFolder,
    #[error("lustrumd is already running")]
    AlreadyRunning,
    #[error("the state folder can't be used: {0}")]
    State(#[source] io::Error),
    #[error("the data folder can't be used: {0}")]
    Data(#[source] io::Error),
    #[error("the data folder is in use by another lustrumd, which has a different state folder")]
    DataInUse,
    #[error("a folder that Lustrum should use has a path that isn't valid Unicode")]
    NotUnicode,
    #[error(
        "folders.toml in the state folder can't be understood. \
         It names the folder of the database, so it isn't replaced"
    )]
    SavedFoldersDamaged,
}

/// What Lustrum reads and writes, apart from its state folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub config: PathBuf,
    pub data: DataFolder,
    /// The Claude Code folder that is collected if the configuration names no source.
    pub default_source: PathBuf,
}

impl Folders {
    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataFolder(PathBuf);

impl DataFolder {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn database(&self) -> PathBuf {
        self.0.join("lustrum.db")
    }

    pub fn copy(&self) -> PathBuf {
        self.0.join("analytics.duckdb")
    }

    pub fn logs(&self) -> PathBuf {
        self.0.join("logs")
    }
}
