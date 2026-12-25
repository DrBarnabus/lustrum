use std::{
    env,
    path::{Path, PathBuf},
};

const HOME: &str = "LUSTRUM_HOME";

#[derive(Debug, thiserror::Error)]
#[error("{HOME} must be set to the folder that Lustrum should use")]
pub struct HomeNotSet;

/// Where Lustrum keeps everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub config: PathBuf,
    pub data: DataFolder,
}

impl Folders {
    pub fn from_environment() -> Result<Self, HomeNotSet> {
        let home = env::var_os(HOME).filter(|home| !home.is_empty()).ok_or(HomeNotSet)?;
        let home = PathBuf::from(home);
        Ok(Self {
            data: DataFolder(home.join("data")),
            config: home,
        })
    }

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

    pub(crate) fn lock(&self) -> PathBuf {
        self.0.join("lustrumd.lock")
    }
}
