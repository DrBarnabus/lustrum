use std::collections::{BTreeSet, HashMap};

use lustrum_model::{Batch, Thread, ThreadId, ThreadKey};

use super::{checkpoint::Checkpoint, reader::Reading, transcript::Transcript};
use crate::claude_code::parser::WorkflowRun;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Run {
    session: String,
    id: String,
}

/// The greatest counts, which is also the one that the store keeps, so the order of the fields matters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Call {
    id: String,
    thread: ThreadId,
}

/// Links the subagents of a workflow run to the call that started it. A run's call is in one transcript and its
/// subagents are in others, so whichever is read last holds the link.
#[derive(Debug, Default)]
pub struct Links {
    calls: HashMap<Run, Call>,
    /// Those whose metadata has been read and names no call.
    subagents: HashMap<Run, BTreeSet<String>>,
}

impl Links {
    pub fn of<'a>(read: impl Iterator<Item = (&'a str, &'a Checkpoint)>) -> Self {
        let mut links = Self::default();
        for (path, checkpoint) in read {
            if let Some(transcript) = Transcript::at(path) {
                links.add_calls(&transcript.thread, &checkpoint.workflow_runs);
                links.add_subagent(&transcript, checkpoint);
            }
        }
        links
    }

    pub fn link(&mut self, transcript: &Transcript, reading: &mut Reading) {
        for run in self.add_calls(&transcript.thread, &reading.started_runs) {
            for subagent in self.subagents.get(&run).into_iter().flatten() {
                self.describe(&run, subagent, &mut reading.batch);
            }
        }
        if let Some(run) = self.add_subagent(transcript, &reading.checkpoint)
            && reading.has_metadata
            && let ThreadId::Subagent(subagent) = &transcript.thread.thread
        {
            self.describe(&run, subagent, &mut reading.batch);
        }
    }

    fn add_calls(&mut self, thread: &ThreadKey, runs: &[WorkflowRun]) -> Vec<Run> {
        let added = runs.iter().map(|started| {
            let run = Run {
                session: thread.session.clone(),
                id: started.run.clone(),
            };
            let call = Call {
                id: started.tool_call.clone(),
                thread: thread.thread.clone(),
            };
            let known = self.calls.entry(run.clone()).or_insert_with(|| call.clone());
            if call > *known {
                *known = call;
            }
            run
        });
        added.collect()
    }

    fn add_subagent(&mut self, transcript: &Transcript, checkpoint: &Checkpoint) -> Option<Run> {
        let ThreadId::Subagent(subagent) = &transcript.thread.thread else {
            return None;
        };
        let run = Run {
            session: transcript.thread.session.clone(),
            id: transcript.run.clone()?,
        };
        let subagents = self.subagents.entry(run.clone()).or_default();
        if checkpoint.is_without_call {
            subagents.insert(subagent.clone());
            Some(run)
        } else {
            subagents.remove(subagent);
            None
        }
    }

    fn describe(&self, run: &Run, subagent: &str, batch: &mut Batch) {
        let Some(call) = self.calls.get(run) else {
            return;
        };
        let key = ThreadKey {
            session: run.session.clone(),
            thread: ThreadId::Subagent(subagent.to_owned()),
        };
        batch.threads.push(Thread {
            key,
            subagent_type: None,
            model: None,
            effort: None,
            depth: None,
            parent: Some(call.thread.clone()),
            spawning_tool_call: Some(call.id.clone()),
        });
    }
}
