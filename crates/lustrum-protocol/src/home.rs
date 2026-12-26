use std::{
    env,
    ffi::OsString,
    io,
    path::{self, Path, PathBuf},
};

/// None of these quote a path, because they are logged.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum HomeError {
    #[error(
        "this is a development build, so LUSTRUM_HOME must be set to a folder for it to use. \
         It would otherwise use the folders of an installed Lustrum"
    )]
    NotSet,
    #[error("the folder that LUSTRUM_HOME names can't be found: {0}")]
    Unusable(#[source] io::Error),
    #[error("the user's home folder can't be found")]
    UserHomeUnknown,
}

/// What decides where the service and its clients find each other.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Home {
    /// `LUSTRUM_HOME`, which makes a separate copy of Lustrum.
    pub lustrum: Option<PathBuf>,
    pub user: Option<PathBuf>,
}

impl Home {
    /// A debug build must be told which folder to use, so that it can't touch an installed copy.
    pub fn read() -> Result<Self, HomeError> {
        Self::from_variable(env::var_os("LUSTRUM_HOME"), env::home_dir())?.allowed_for(cfg!(debug_assertions))
    }

    fn from_variable(lustrum: Option<OsString>, user: Option<PathBuf>) -> Result<Self, HomeError> {
        let lustrum = lustrum.filter(|folder| !folder.is_empty()).map(path::absolute);
        Ok(Self {
            lustrum: lustrum.transpose().map_err(HomeError::Unusable)?,
            user,
        })
    }

    fn allowed_for(self, is_debug_build: bool) -> Result<Self, HomeError> {
        if is_debug_build && self.lustrum.is_none() {
            return Err(HomeError::NotSet);
        }
        Ok(self)
    }

    /// Every folder that Lustrum chooses by itself is in here.
    pub fn base(&self) -> Result<&Path, HomeError> {
        self.lustrum.as_deref().map_or_else(|| self.user_folder(), Ok)
    }

    pub fn user_folder(&self) -> Result<&Path, HomeError> {
        let user = self.user.as_deref().filter(|folder| folder.is_absolute());
        user.ok_or(HomeError::UserHomeUnknown)
    }

    /// No other variable may move it, because the service and its clients must always find each other there.
    pub fn state_folder(&self) -> Result<PathBuf, HomeError> {
        let (mut folder, inside): (_, &[_]) = match &self.lustrum {
            Some(lustrum) => (lustrum.clone(), &["state"]),
            None => (self.user_folder()?.to_owned(), &[".local", "state", "lustrum"]),
        };
        folder.extend(inside);
        Ok(folder)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(lustrum: Option<&Path>, user: Option<&Path>) -> Home {
        Home {
            lustrum: lustrum.map(Path::to_owned),
            user: user.map(Path::to_owned),
        }
    }

    #[test]
    fn a_debug_build_needs_a_home_and_a_release_build_does_not() {
        let folder = tempfile::tempdir().unwrap();
        let without = home(None, Some(folder.path()));
        let with = home(Some(folder.path()), Some(folder.path()));

        let refusal = without.clone().allowed_for(true).unwrap_err();

        assert!(refusal.to_string().contains("LUSTRUM_HOME must be set"), "{refusal}");
        assert!(without.allowed_for(false).is_ok());
        assert!(with.clone().allowed_for(true).is_ok());
        assert!(with.allowed_for(false).is_ok());
    }

    #[test]
    fn an_empty_variable_is_not_set_and_a_relative_home_is_made_absolute() {
        let empty = Home::from_variable(Some(OsString::new()), None).unwrap();
        assert_eq!(empty, Home::default());

        let relative = Home::from_variable(Some("home".into()), None).unwrap();
        assert!(relative.lustrum.is_some_and(|home| home.is_absolute()));
    }

    #[test]
    fn only_lustrum_home_moves_the_state_folder() {
        let folder = tempfile::tempdir().unwrap();
        let (sam, copy) = (folder.path().join("sam"), folder.path().join("copy"));

        let installed = home(None, Some(&sam)).state_folder().unwrap();
        assert_eq!(installed, sam.join(".local").join("state").join("lustrum"));
        for user in [None, Some(sam.as_path())] {
            assert_eq!(home(Some(&copy), user).state_folder().unwrap(), copy.join("state"));
        }
        for user in [None, Some(Path::new("sam"))] {
            assert!(matches!(
                home(None, user).state_folder(),
                Err(HomeError::UserHomeUnknown)
            ));
        }
    }
}
