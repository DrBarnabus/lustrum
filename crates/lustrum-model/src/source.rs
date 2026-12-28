use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::named::named;

/// The agent type of Claude Code, as sources and sessions have it.
pub const CLAUDE_CODE: &str = "claude-code";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub path: String,
    pub agent_type: String,
    pub mode: SourceMode,
    pub state: SourceState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SourceMode {
    Auto,
    Watch,
    Poll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SourceState {
    Online,
    Offline,
}

/// How changes to a source are noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Following {
    Watching,
    Polling(PollReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PollReason {
    /// The source's own mode asks for it.
    Configured,
    /// The source is on a file system that needn't report every change.
    RemoteFileSystem,
    CannotWatch,
    /// The watcher didn't report a change. Lasts for as long as the source is followed.
    MissedChange,
}

/// What a source has that isn't stored yet, as far as it has been listed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remaining {
    pub files: u64,
    pub bytes: u64,
}

/// What is stored about one source item, for its collector to carry on from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceItem {
    pub name: String,
    pub checkpoint: Vec<u8>,
    pub reading: u32,
    /// The newest that has read the item.
    pub parser_version: u32,
    /// It has gone from its source, but what was read from it is kept.
    pub expired: bool,
}

named!(SourceMode, SourceState);
