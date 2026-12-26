use lustrum_model::{ThreadId, ThreadKey};

use crate::claude_code::parser::Content;

pub const PROJECTS: &str = "projects";
pub const SUBAGENTS: &str = "subagents";

const WORKFLOWS: &str = "workflows";
/// Beside [`SUBAGENTS`]. They hold what tools answered, and the scripts and results of workflows.
const UNUSED_FOLDERS: [&str; 2] = ["tool-results", WORKFLOWS];
/// Beside [`SUBAGENTS`]. One of them repeats usage of a compaction that [`CLIENT_REQUESTS`] has already.
const UNUSED_FILES: [&str; 2] = ["custom-title.json", "precompact.json"];
/// What Finder and Explorer leave in any folder.
const FILES_OF_SYSTEMS: [&str; 3] = [".DS_Store", "Thumbs.db", "desktop.ini"];
const TRANSCRIPT: &str = ".jsonl";
const METADATA: &str = ".meta.json";
const SUBAGENT: &str = "agent-";
/// Of files that describe a subagent or a forked skill.
const UNUSED_ENDINGS: [&str; 3] = [METADATA, ".forked-skill.json", ".forked-skill.marker.json"];
const JOURNAL: &str = "journal.jsonl";
const CLIENT_REQUESTS: [&str; 2] = ["model-calls", "calls.jsonl.record"];

/// What the path of a transcript says about it. Every path here is relative to the source, with `/` between its names
/// on every platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub thread: ThreadKey,
    pub content: Content,
    /// The workflow run that a subagent is part of.
    pub run: Option<String>,
}

impl Transcript {
    /// `None` if a file with that path isn't read.
    pub fn at(path: &str) -> Option<Self> {
        let names: Vec<_> = path.split('/').collect();
        if let [PROJECTS, _, session, SUBAGENTS, rest @ ..] = names.as_slice()
            && rest == CLIENT_REQUESTS
        {
            return Some(Self {
                thread: ThreadKey {
                    session: (*session).to_owned(),
                    thread: ThreadId::Main,
                },
                content: Content::ClientRequests,
                run: None,
            });
        }
        let (file, folders) = names.split_last()?;
        let name = file.strip_suffix(TRANSCRIPT)?;
        let (session, thread, groups) = match (folders, name.strip_prefix(SUBAGENT)) {
            ([PROJECTS, _], None) if !name.is_empty() => (name, ThreadId::Main, [].as_slice()),
            ([PROJECTS, _, session, SUBAGENTS, groups @ ..], Some(agent)) if !agent.is_empty() => {
                (*session, ThreadId::Subagent(agent.to_owned()), groups)
            }
            _ => return None,
        };
        let run = groups.iter().skip_while(|name| **name != WORKFLOWS).nth(1);
        Some(Self {
            thread: ThreadKey {
                session: session.to_owned(),
                thread,
            },
            content: Content::Thread,
            run: run.map(|run| (*run).to_owned()),
        })
    }

    /// Whether it is directly in its project's folder.
    pub fn is_main_thread(&self) -> bool {
        self.content == Content::Thread && self.thread.thread == ThreadId::Main
    }
}

/// Whether a file in a session's folder is of a kind that nobody has decided what to do with.
pub fn is_unknown(path: &str) -> bool {
    let is_unused = match path.split('/').collect::<Vec<_>>().as_slice() {
        [PROJECTS, _, _, folder, ..] if UNUSED_FOLDERS.contains(folder) => true,
        [PROJECTS, _, _, .., file] if FILES_OF_SYSTEMS.iter().any(|name| name.eq_ignore_ascii_case(file)) => true,
        [PROJECTS, _, _, file] => UNUSED_FILES.contains(file),
        [PROJECTS, _, _, SUBAGENTS, .., file] => {
            *file == JOURNAL || UNUSED_ENDINGS.iter().any(|ending| file.ends_with(ending))
        }
        [PROJECTS, _, _, _, ..] => false,
        _ => true,
    };
    !is_unused && Transcript::at(path).is_none()
}

pub fn metadata_of(transcript: &str) -> String {
    let name = transcript.strip_suffix(TRANSCRIPT).unwrap_or(transcript);
    format!("{name}{METADATA}")
}

pub fn described_by(metadata: &str) -> Option<String> {
    let name = metadata.strip_suffix(METADATA)?;
    Some(format!("{name}{TRANSCRIPT}"))
}

/// The transcript of the session that a folder belongs to.
pub fn main_thread_beside(session: &str) -> String {
    format!("{session}{TRANSCRIPT}")
}

/// Where the subagents of a transcript's session are kept, if it has any.
pub fn subagents_beside(transcript: &str) -> Option<String> {
    let mut names = transcript.split('/');
    let (projects, project, session) = (names.next()?, names.next()?, names.next()?);
    let session = session.strip_suffix(TRANSCRIPT).unwrap_or(session);
    Some(format!("{projects}/{project}/{session}/{SUBAGENTS}"))
}
