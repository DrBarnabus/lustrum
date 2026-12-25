use std::{
    collections::BTreeMap,
    fs::{self, DirEntry, Metadata},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use lustrum_model::Timestamp;
use serde::{Deserialize, Serialize};

use super::transcript::PROJECTS;
use crate::{UnreachableSource, volume::Volume};

/// Shows that a file has changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub modified_at: Timestamp,
}

impl From<&Metadata> for Stamp {
    fn from(metadata: &Metadata) -> Self {
        let modified_at = metadata.modified().ok().map(jiff::Timestamp::try_from);
        Self {
            size: metadata.len(),
            modified_at: modified_at.map_or(0, |time| time.map_or(0, |time| time.as_millisecond())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    File(Stamp),
    Folder,
    LinkedFolder,
    /// Something is there, but not what.
    Unknown,
}

pub type Listing = BTreeMap<String, Entry>;

/// The files of a source. They are never written to, and only open for as long as it takes to read them.
#[derive(Debug, Clone)]
pub struct Disk {
    root: PathBuf,
}

impl Disk {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn open_path(&self, path: &str) -> PathBuf {
        let mut full = self.root.clone();
        full.extend(path.split('/'));
        full
    }

    /// The opposite of [`Self::open_path`], or `None` if it is outside the source.
    pub fn relative(&self, path: &Path) -> Option<String> {
        let names = path.strip_prefix(&self.root).ok()?.iter().map(|name| name.to_str());
        Some(names.collect::<Option<Vec<_>>>()?.join("/"))
    }

    /// A source without any projects yet can be reached.
    pub fn check(&self) -> Result<(), UnreachableSource> {
        match fs::read_dir(self.open_path(PROJECTS)) {
            Err(error) if error.kind() == ErrorKind::NotFound => fs::read_dir(&self.root)?,
            projects => projects?,
        };
        Ok(())
    }

    /// The projects are where the transcripts are, and can be a link to somewhere else.
    pub fn volume(&self) -> Result<Volume, UnreachableSource> {
        let root = Volume::of(&self.root)?;
        match Volume::of(&self.open_path(PROJECTS)) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(root),
            projects => Ok(root.and(projects?)),
        }
    }

    pub fn stamp(&self, path: &str) -> io::Result<Stamp> {
        Ok(Stamp::from(&fs::metadata(self.open_path(path))?))
    }

    pub fn list(&self, folder: &str) -> io::Result<Listing> {
        let mut listing = Listing::new();
        for entry in fs::read_dir(self.open_path(folder))? {
            let entry = entry?;
            if let Ok(name) = entry.file_name().into_string() {
                listing.insert(name, look_at(&entry).unwrap_or(Entry::Unknown));
            }
        }
        Ok(listing)
    }
}

fn look_at(entry: &DirEntry) -> io::Result<Entry> {
    let is_link = entry.file_type()?.is_symlink();
    let metadata = if is_link {
        fs::metadata(entry.path())?
    } else {
        entry.metadata()?
    };
    Ok(match (metadata.is_dir(), is_link) {
        (true, true) => Entry::LinkedFolder,
        (true, false) => Entry::Folder,
        (false, _) => Entry::File(Stamp::from(&metadata)),
    })
}
