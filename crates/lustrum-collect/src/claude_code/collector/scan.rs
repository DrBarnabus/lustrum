use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry as Slot},
    io::{self, ErrorKind},
    iter,
    rc::Rc,
};

use lustrum_model::Timestamp;

use super::{
    Failure,
    disk::{Disk, Entry, Listing, Stamp},
    kind_of,
    transcript::{
        PROJECTS, SUBAGENTS, Transcript, described_by, is_unknown, main_thread_beside, metadata_of, subagents_beside,
    },
};

const IGNORES_CASE: bool = cfg!(any(windows, target_os = "macos"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub file: Stamp,
    pub metadata: Option<Stamp>,
}

/// One look at the folders of a source. Each is listed at most once.
pub struct Scan<'a> {
    disk: &'a Disk,
    listings: HashMap<String, Option<Rc<Listing>>>,
    searched: BTreeSet<String>,
    has_searched_main_threads: bool,
    pub transcripts: BTreeMap<String, Found>,
    /// Files of sessions that nobody reads, unless they are known to be of no use.
    pub unread: BTreeSet<String>,
    pub failures: Vec<Failure>,
}

impl<'a> Scan<'a> {
    pub fn new(disk: &'a Disk) -> Self {
        Self {
            disk,
            listings: HashMap::new(),
            searched: BTreeSet::new(),
            has_searched_main_threads: false,
            transcripts: BTreeMap::new(),
            unread: BTreeSet::new(),
            failures: Vec::new(),
        }
    }

    pub fn find_everything(&mut self) {
        self.find_main_threads();
        for project in self.folders(PROJECTS) {
            self.find_all_in_project(&project);
        }
        self.searched.insert(PROJECTS.to_owned());
    }

    /// Finds the unread files outside the folders of subagents, which are listed for their transcripts anyway.
    pub fn find_unread_outside_subagents(&mut self) {
        for project in self.folders(PROJECTS) {
            for session in self.folders(&project) {
                let has_main_thread = self.transcripts.contains_key(&main_thread_beside(&session));
                let listing = self.list(&session).unwrap_or_default();
                if has_main_thread || listing.contains_key(SUBAGENTS) {
                    self.find_unread_in(&session);
                }
            }
        }
    }

    fn find_unread_in(&mut self, folder: &str) {
        let listing = self.list(folder).unwrap_or_default();
        for (name, entry) in listing.iter().filter(|(name, _)| *name != SUBAGENTS) {
            let path = format!("{folder}/{name}");
            match entry {
                Entry::File(_) if is_unknown(&path) => {
                    self.unread.insert(path);
                }
                Entry::Folder if is_unknown(&path) => self.find_unread_in(&path),
                _ => {}
            }
        }
    }

    fn find_main_threads(&mut self) {
        for project in self.folders(PROJECTS) {
            self.find_files(&project);
        }
        self.has_searched_main_threads = true;
    }

    /// Finds every main thread, and every subagent of the sessions with a transcript that changed since then. `known`
    /// holds those that had already changed the last time.
    pub fn find_changed_since<'k>(&mut self, since: Timestamp, known: impl Iterator<Item = &'k str>) {
        self.find_main_threads();
        let mut recent: BTreeSet<_> = known.filter_map(subagents_beside).collect();
        let found = self.transcripts.iter();
        let found = found.filter(|(_, found)| found.file.modified_at >= since);
        recent.extend(found.filter_map(|(path, _)| subagents_beside(path)));
        for folder in recent {
            self.find_all_in(&folder);
            self.searched.insert(folder);
        }
    }

    /// Finds a transcript, the one that a metadata file describes, or everything in a folder.
    pub fn find_at(&mut self, path: &str, is_known: impl Fn(&str) -> bool) {
        let path = described_by(path).unwrap_or_else(|| path.to_owned());
        let path = if is_known(&path) { path } else { self.spelled(path) };
        if Transcript::at(&path).is_some() {
            self.find_file(&path);
        } else {
            match path.split('/').collect::<Vec<_>>().as_slice() {
                [""] | [PROJECTS] => self.find_everything(),
                [PROJECTS, _] => {
                    self.find_files(&path);
                    self.find_all_in_project(&path);
                }
                [PROJECTS, _, _] => self.find_all_in(&format!("{path}/{SUBAGENTS}")),
                [PROJECTS, _, _, SUBAGENTS, ..] => self.find_all_in(&path),
                _ => {}
            }
        }
        self.searched.insert(path);
    }

    /// Finds every transcript of a session, whichever projects it is in, and looks again for those that are `known`.
    pub fn find_session<'k>(&mut self, id: &str, known: impl Iterator<Item = &'k str>) {
        let known = known.filter(|path| Transcript::at(path).is_some_and(|transcript| transcript.thread.session == id));
        let mut folders: BTreeSet<_> = known.filter_map(subagents_beside).collect();
        let main_thread = main_thread_beside(id);
        for project in self.folders(PROJECTS) {
            let listing = self.list(&project).unwrap_or_default();
            if listing.contains_key(&main_thread) || listing.contains_key(id) {
                folders.extend(subagents_beside(&format!("{project}/{main_thread}")));
            }
        }
        for subagents in folders {
            if let Some((session, _)) = subagents.rsplit_once('/') {
                let main_thread = main_thread_beside(session);
                self.find_file(&main_thread);
                self.searched.insert(main_thread);
            }
            self.find_all_in(&subagents);
            self.searched.insert(subagents);
        }
    }

    fn find_file(&mut self, path: &str) {
        match self.disk.stamp(path) {
            Ok(file) => {
                let metadata = self.disk.stamp(&metadata_of(path)).ok();
                self.transcripts.insert(path.to_owned(), Found { file, metadata });
            }
            Err(error) => self.report(path, &error),
        }
    }

    fn find_files(&mut self, folder: &str) {
        let Some(listing) = self.list(folder) else {
            return;
        };
        for (name, entry) in listing.iter() {
            let path = format!("{folder}/{name}");
            let Entry::File(file) = *entry else {
                continue;
            };
            if Transcript::at(&path).is_some() {
                let metadata = match listing.get(&metadata_of(name)) {
                    Some(Entry::File(metadata)) => Some(*metadata),
                    _ => None,
                };
                self.transcripts.insert(path, Found { file, metadata });
            } else if is_unknown(&path) {
                self.unread.insert(path);
            }
        }
    }

    fn find_all_in_project(&mut self, project: &str) {
        for session in self.folders(project) {
            self.find_all_in(&format!("{session}/{SUBAGENTS}"));
        }
    }

    fn find_all_in(&mut self, folder: &str) {
        self.find_files(folder);
        let Some(listing) = self.list(folder) else {
            return;
        };
        // A link could lead back to a folder that it is in.
        for (name, _) in listing.iter().filter(|(_, entry)| **entry == Entry::Folder) {
            self.find_all_in(&format!("{folder}/{name}"));
        }
    }

    /// Whether the transcript wasn't found although it was searched for.
    pub fn should_have_found(&self, transcript: &str) -> bool {
        if self.transcripts.contains_key(transcript) {
            return false;
        }
        self.has_covered(transcript)
    }

    /// Whether a problem with that file or folder would have shown.
    pub fn has_covered(&self, path: &str) -> bool {
        let transcript = described_by(path);
        let path = transcript.as_deref().unwrap_or(path);
        let holds_main_threads = match Transcript::at(path) {
            Some(transcript) => transcript.is_main_thread(),
            None => path.split('/').count() <= 2,
        };
        let mut folders = iter::successors(Some(path), |path| path.rsplit_once('/').map(|(folder, _)| folder));
        (holds_main_threads && self.has_searched_main_threads) || folders.any(|folder| self.searched.contains(folder))
    }

    /// Whether the folder that held it, or one further up, can be read and no longer has it.
    pub fn has_gone(&mut self, transcript: &str) -> bool {
        for (slash, _) in transcript.match_indices('/') {
            let (folder, rest) = transcript.split_at(slash);
            let Some(listing) = self.list(folder) else {
                return false;
            };
            if rest.split('/').nth(1).is_none_or(|name| !listing.contains_key(name)) {
                return true;
            }
        }
        false
    }

    /// The path as the disk spells it, so that a transcript never gets two names.
    fn spelled(&mut self, path: String) -> String {
        if !IGNORES_CASE {
            return path;
        }
        let mut names = path.split('/');
        if !names.next().is_some_and(|name| name.eq_ignore_ascii_case(PROJECTS)) {
            return path;
        }
        let mut spelled = PROJECTS.to_owned();
        for name in names {
            let listing = self.list(&spelled).unwrap_or_default();
            let known = match listing.get_key_value(name) {
                Some((known, _)) => Some(known),
                None => listing.keys().find(|known| known.eq_ignore_ascii_case(name)),
            };
            spelled = format!("{spelled}/{}", known.map_or(name, String::as_str));
        }
        spelled
    }

    fn folders(&mut self, folder: &str) -> Vec<String> {
        let listing = self.list(folder).unwrap_or_default();
        let folders = listing
            .iter()
            .filter(|(_, entry)| matches!(entry, Entry::Folder | Entry::LinkedFolder));
        folders.map(|(name, _)| format!("{folder}/{name}")).collect()
    }

    /// `None` if it can't be listed, which says nothing about what is in it.
    fn list(&mut self, folder: &str) -> Option<Rc<Listing>> {
        let unknown = match self.listings.entry(folder.to_owned()) {
            Slot::Occupied(listed) => return listed.get().clone(),
            Slot::Vacant(unknown) => unknown,
        };
        match self.disk.list(folder) {
            Ok(listing) => unknown.insert(Some(Rc::new(listing))).clone(),
            Err(error) => {
                unknown.insert(None);
                self.report(folder, &error);
                None
            }
        }
    }

    fn report(&mut self, path: &str, error: &io::Error) {
        if !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) {
            self.failures.push(Failure {
                path: path.to_owned(),
                error: kind_of(error),
            });
        }
    }
}
