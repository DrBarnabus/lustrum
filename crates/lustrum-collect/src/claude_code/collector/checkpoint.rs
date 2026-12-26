use lustrum_model::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::disk::Stamp;
use crate::claude_code::parser::{State, WorkflowRun};

/// Must be raised whenever a checkpoint written before would be misunderstood. It is then treated as missing.
const VERSION: u32 = 1;

/// How much of each end of what has been read is compared.
pub const END_LENGTH: u64 = 4096;

/// How far a transcript has been read, and what is needed to carry on from there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// The oldest that any of the current reading was read by.
    pub parser_version: u32,
    pub file: Stamp,
    /// Always the start of a line.
    pub position: u64,
    pub ends: u64,
    pub state: State,
    /// The times of the first and last event so far.
    pub events: Option<(Timestamp, Timestamp)>,
    pub metadata: Option<Stamp>,
    /// Whether well-formed metadata was read and names no call that spawned the subagent. Until then it may still name
    /// one, and a link to another call could never be taken back.
    pub is_without_call: bool,
    pub workflow_runs: Vec<WorkflowRun>,
}

#[derive(Serialize, Deserialize)]
struct Versioned<T> {
    version: u32,
    checkpoint: T,
}

impl Checkpoint {
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let stored: Versioned<Self> = serde_json::from_slice(bytes).ok()?;
        (stored.version == VERSION).then_some(stored.checkpoint)
    }

    /// Empty, and so treated as missing, if it can't be written.
    pub fn encode(&self) -> Vec<u8> {
        let stored = Versioned {
            version: VERSION,
            checkpoint: self,
        };
        serde_json::to_vec(&stored).unwrap_or_default()
    }
}

/// The first and last few bytes of what has been read. As long as they are in place, the file is still the same one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ends {
    pub first: Vec<u8>,
    pub last: Vec<u8>,
}

impl Ends {
    pub fn extend(&mut self, line: &[u8]) {
        let length = END_LENGTH as usize;
        let missing = length.saturating_sub(self.first.len());
        self.first.extend(line.iter().take(missing));
        let new = line.get(line.len().saturating_sub(length)..).unwrap_or(line);
        let surplus = (self.last.len() + new.len()).saturating_sub(length);
        self.last.drain(..surplus);
        self.last.extend(new);
    }

    pub fn hash(&self) -> u64 {
        let hash = Sha256::new()
            .chain_update(&self.first)
            .chain_update(&self.last)
            .finalize();
        hash.iter()
            .take(8)
            .fold(0, |number, byte| (number << 8) | u64::from(*byte))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn different_ends_have_different_hashes() {
        let hashes: BTreeSet<_> = (0..1000)
            .map(|number| {
                let mut ends = Ends::default();
                ends.extend(format!("pear {number}\n").as_bytes());
                ends.hash()
            })
            .collect();

        assert_eq!(hashes.len(), 1000);
    }
}
