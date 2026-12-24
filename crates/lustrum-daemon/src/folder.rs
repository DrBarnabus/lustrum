use std::{
    env,
    path::{Path, PathBuf},
};

const HOME: &str = "LUSTRUM_HOME";

#[derive(Debug, thiserror::Error)]
#[error("{HOME} must be set to the folder that Lustrum should use")]
pub struct HomeNotSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataFolder(PathBuf);

impl DataFolder {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn from_environment() -> Result<Self, HomeNotSet> {
        let home = env::var_os(HOME).filter(|home| !home.is_empty()).ok_or(HomeNotSet)?;
        Ok(Self(PathBuf::from(home).join("data")))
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
