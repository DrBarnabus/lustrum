use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use super::eventually;

/// A made-up `~/.claude`. Every path is relative to it, with `/` between names.
#[derive(Debug, Clone)]
pub struct Claude {
    root: PathBuf,
}

impl Claude {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Its entry in the configuration, which more keys can follow.
    pub fn as_source(&self, name: &str) -> String {
        format!("[[source]]\nname = '{name}'\npath = '{}'\n", self.root.display())
    }

    pub fn path(&self, path: &str) -> PathBuf {
        let mut full = self.root.clone();
        full.extend(path.split('/'));
        full
    }

    /// Creates the file, or replaces what is in it.
    pub fn write(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    pub fn append(&self, path: &str, content: impl AsRef<[u8]>) {
        let mut file = OpenOptions::new().append(true).open(self.path(path)).unwrap();
        file.write_all(content.as_ref()).unwrap();
    }

    pub fn remove(&self, path: &str) {
        let path = self.path(path);
        // Windows refuses to remove a folder for as long as a file that was in it is open.
        eventually("it can be removed", || {
            let _ = if path.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            !path.exists()
        });
    }
}
