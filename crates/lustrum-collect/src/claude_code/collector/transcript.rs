use lustrum_model::{ThreadId, ThreadKey};

use crate::claude_code::parser::Content;

pub const PROJECTS: &str = "projects";
pub const SUBAGENTS: &str = "subagents";

const WORKFLOWS: &str = "workflows";
const TRANSCRIPT: &str = ".jsonl";
const METADATA: &str = ".meta.json";
const SUBAGENT: &str = "agent-";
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

pub fn metadata_of(transcript: &str) -> String {
    let name = transcript.strip_suffix(TRANSCRIPT).unwrap_or(transcript);
    format!("{name}{METADATA}")
}

pub fn described_by(metadata: &str) -> Option<String> {
    let name = metadata.strip_suffix(METADATA)?;
    Some(format!("{name}{TRANSCRIPT}"))
}

/// Where the subagents of a transcript's session are kept, if it has any.
pub fn subagents_beside(transcript: &str) -> Option<String> {
    let mut names = transcript.split('/');
    let (projects, project, session) = (names.next()?, names.next()?, names.next()?);
    let session = session.strip_suffix(TRANSCRIPT).unwrap_or(session);
    Some(format!("{projects}/{project}/{session}/{SUBAGENTS}"))
}
