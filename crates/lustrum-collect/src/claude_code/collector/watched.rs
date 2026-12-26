use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use super::{
    disk::Disk,
    transcript::{PROJECTS, SUBAGENTS, Transcript, described_by},
};
use crate::{UnreachableSource, volume::Volume};

/// What a notification means for a source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The transcript or its metadata.
    Transcript(PathBuf),
    /// Transcripts may have come or gone anywhere in it.
    Folder(PathBuf),
    /// One of the watched folders has come or gone, or is a different one now.
    Watched,
}

/// The folders of a source that must be watched. Those beside them are busy and hold no transcripts.
#[derive(Debug, Clone)]
pub struct Watched {
    disk: Disk,
}

impl Watched {
    pub fn new(disk: Disk) -> Self {
        Self { disk }
    }

    /// Only what is directly in it matters, to notice when [`Self::projects`] comes and goes.
    pub fn root(&self) -> &Path {
        self.disk.root()
    }

    /// Everything in it matters. It may not exist yet.
    pub fn projects(&self) -> PathBuf {
        self.disk.open_path(PROJECTS)
    }

    pub fn has_projects(&self) -> Result<bool, UnreachableSource> {
        match fs::metadata(self.projects()) {
            Err(error) if error.kind() == ErrorKind::NotFound => self.disk.check().map(|()| false),
            _ => Ok(true),
        }
    }

    pub fn volume(&self) -> Result<Volume, UnreachableSource> {
        self.disk.volume()
    }

    /// Whether it is in the source, but nothing that happens to it can concern a transcript.
    pub fn can_ignore(&self, path: &Path) -> bool {
        self.disk.relative(path).is_some() && self.change_at(path, true).is_none()
    }

    /// `None` if it can't concern a transcript. `has_moved` says that something has come, gone or been renamed, rather
    /// than been changed where it is.
    pub fn change_at(&self, path: &Path, has_moved: bool) -> Option<Change> {
        let path = self.disk.relative(path)?;
        let transcript = described_by(&path).unwrap_or_else(|| path.clone());
        if Transcript::at(&transcript).is_some() {
            return Some(Change::Transcript(self.disk.open_path(&transcript)));
        }
        let names: Vec<_> = path.split('/').collect();
        match names.as_slice() {
            _ if !has_moved => None,
            [""] | [PROJECTS] => Some(Change::Watched),
            [PROJECTS, _] | [PROJECTS, _, _] | [PROJECTS, _, _, SUBAGENTS, ..] => {
                Some(Change::Folder(self.disk.open_path(&path)))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "projects/C--dev-orchard/5e55";

    #[test]
    fn a_source_that_is_gone_is_not_one_without_projects() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join(".claude");
        let watched = Watched::new(Disk::new(&root));

        fs::create_dir_all(watched.projects()).unwrap();
        assert!(watched.has_projects().unwrap());
        fs::remove_dir(watched.projects()).unwrap();
        assert!(!watched.has_projects().unwrap());
        fs::remove_dir(&root).unwrap();
        assert!(watched.has_projects().is_err());
    }

    #[test]
    fn only_what_can_concern_a_transcript_counts() {
        let root = Path::new("home").join(".claude");
        let disk = Disk::new(&root);
        let watched = Watched::new(disk.clone());
        let transcript = |path: &str| Some(Change::Transcript(disk.open_path(path)));
        let folder = |path: &str| Some(Change::Folder(disk.open_path(path)));
        let main = format!("{SESSION}.jsonl");
        let subagent = format!("{SESSION}/subagents/workflows/wf_1/agent-a1.jsonl");
        let requests = format!("{SESSION}/subagents/model-calls/calls.jsonl.record");

        for (path, when_moved, when_changed) in [
            (main.clone(), transcript(&main), transcript(&main)),
            (subagent.clone(), transcript(&subagent), transcript(&subagent)),
            (
                subagent.replace(".jsonl", ".meta.json"),
                transcript(&subagent),
                transcript(&subagent),
            ),
            (requests.clone(), transcript(&requests), transcript(&requests)),
            (SESSION.to_owned(), folder(SESSION), None),
            (
                "projects/C--dev-orchard".to_owned(),
                folder("projects/C--dev-orchard"),
                None,
            ),
            (
                format!("{SESSION}/subagents"),
                folder(&format!("{SESSION}/subagents")),
                None,
            ),
            ("projects".to_owned(), Some(Change::Watched), None),
            (format!("{SESSION}/tool-results"), None, None),
            (format!("{SESSION}/tool-results/toolu_1.txt"), None, None),
            ("history.jsonl".to_owned(), None, None),
            ("todos/5e55.json".to_owned(), None, None),
        ] {
            let full = disk.open_path(&path);
            assert_eq!(watched.change_at(&full, true), when_moved, "{path}");
            assert_eq!(watched.change_at(&full, false), when_changed, "{path}");
        }
        assert_eq!(watched.change_at(&root, true), Some(Change::Watched));
        assert_eq!(watched.change_at(Path::new("home"), true), None);
        assert!(!watched.can_ignore(Path::new("home")));
    }
}
