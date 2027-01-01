use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::{Timestamp, named::named, share};

/// What was read from one source item since its last checkpoint.
///
/// `None` always means "not seen in this batch". Anything may be described again, in the same batch or a later one,
/// and what is known about it is combined. Describing each thing once per batch saves work for the store and its readers.
/// A collector must make the IDs of messages, client requests and tool calls unique across all sessions and agents, even
/// if an agent's own aren't.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub source: String,
    pub item: String,
    /// The newest version that knows a value counts. An older one only fills in what is missing.
    pub parser_version: u32,
    /// Raised each time the item is read from the start because its content was replaced or the parser is newer, and
    /// kept when it is read again for any other reason. What an earlier reading said about sessions and messages is
    /// replaced, so the first batch of a new reading must cover the whole item as it is then. So must the first batch of
    /// a new item, with each message described once, because a newer parser then corrects what an expired copy had.
    pub reading: u32,
    pub checkpoint: Vec<u8>,
    pub sessions: Vec<Session>,
    pub threads: Vec<Thread>,
    pub turns: Vec<Turn>,
    pub turn_spans: Vec<TurnSpan>,
    pub messages: Vec<Message>,
    pub client_requests: Vec<ClientRequest>,
    pub tool_starts: Vec<ToolStart>,
    pub tool_results: Vec<ToolResult>,
    pub compactions: Vec<Compaction>,
    pub recorded_totals: Vec<RecordedTotal>,
    /// At most one for each reason.
    pub skipped: Vec<Skipped>,
}

/// Records, or parts of them, that couldn't be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub reason: SkipReason,
    /// The position of the record, once for each time, in the order they were read. Each time counts once, however often
    /// it is described in the same reading.
    pub positions: Vec<u64>,
}

/// Only fixed words of the collector and names that can't be content.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    Malformed {
        error: String,
    },
    /// The parser has never heard of that type.
    UnknownType {
        /// What kind of thing has the type.
        of: String,
        /// `None` if it has none, or one that may be content.
        name: Option<String>,
    },
}

/// How often one source item gave the same reason to skip something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedCount {
    pub reason: SkipReason,
    pub times: u64,
}

/// The first and last record that a description was read from. Positions rise in the order an item is read.
///
/// A record that was changed in place needs a higher `last` when it is described again in the same reading. With an
/// equal one, its new values only fill in what is missing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Positions {
    pub first: u64,
    pub last: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadId {
    #[default]
    Main,
    /// Never empty.
    Subagent(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ThreadKey {
    pub session: String,
    pub thread: ThreadId,
}

/// Where records disagree, the first known directory and entrypoint count, and the last known project, title and client
/// version.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    /// Whether what the batch was read from holds the main thread, and not only a part such as a subagent.
    pub holds_main_thread: bool,
    /// Follows the same rule as the `last` of [`Positions`] when a title, client version or project has changed.
    pub last_position: u64,
    pub first_event_at: Option<Timestamp>,
    pub last_event_at: Option<Timestamp>,
    /// The project of the directory it started in, or `None` if that can't be resolved now, for example because the
    /// directory has been deleted. A later batch leaves it `None` unless it is known to be that one.
    pub project: Option<Project>,
    /// What the project probably is when it can't be resolved now. The first guess counts until a project is known, and
    /// never replaces one.
    pub guessed_project: Option<Project>,
    pub start_directory: Option<String>,
    pub entrypoint: Option<String>,
    pub title: Option<String>,
    pub client_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Project {
    pub root_path: String,
    /// `None` for this machine.
    pub host: Option<String>,
    pub display_name: String,
}

/// Holds only facts fixed at creation: what can change later, such as the model in use, comes from the model calls.
///
/// A parent and a call that are described together stay together. Whatever the parser versions, they count before a
/// parent or a call that is described alone, which only fills in what is missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub key: ThreadKey,
    pub subagent_type: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub depth: Option<u32>,
    /// Always in the same session.
    pub parent: Option<ThreadId>,
    pub spawning_tool_call: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub thread: ThreadKey,
    pub id: String,
    pub started_at: Option<Timestamp>,
    /// Always the first value known for the turn, even when a later batch describes the turn again.
    pub started_by: Option<StartedBy>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum StartedBy {
    Person,
    /// A program that uses the agent through its SDK.
    Sdk,
    /// News of a background task.
    Task,
    /// Another agent.
    Agent,
    Schedule,
    /// The agent's own client.
    Client,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSpan {
    pub thread: ThreadKey,
    pub turn: String,
    pub id: String,
    pub ended_at: Timestamp,
    pub duration_ms: u64,
}

/// One or more records of a message. Where records disagree, the last one that knows a value counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub thread: ThreadKey,
    pub positions: Positions,
    /// The earliest time of any described record.
    pub occurred_at: Timestamp,
    /// The latest time of any described record.
    pub ended_at: Timestamp,
    pub turn: Option<String>,
    pub location: Option<Location>,
    pub stop_reason: Option<String>,
    pub skill: Option<String>,
    pub effort: Option<String>,
    pub context_tokens: Option<u64>,
    /// Either every call known so far, in order, or empty if the described records name none.
    pub model_calls: Vec<ModelCall>,
    /// Each call once, as the first record that holds it describes it. When a call is described again in the same
    /// reading, only a missing descriptor or input size is filled in, whatever the message's positions.
    pub tool_calls: Vec<ToolCall>,
}

/// A request that an agent's client made for itself. It counts as usage of its thread and as nothing else: it is no
/// message, and shows no activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientRequest {
    /// Never that of a message.
    pub id: String,
    pub thread: ThreadKey,
    pub purpose: RequestPurpose,
    /// Follows the same rule as [`Positions`].
    pub position: u64,
    pub started_at: Timestamp,
    pub ended_at: Timestamp,
    /// The turn of the session's main thread that it was made in, whatever its own thread is. Unlike the turn of a
    /// message, it may not exist.
    pub turn: Option<String>,
    pub location: Option<Location>,
    pub effort: Option<String>,
    /// Every step, in order.
    pub model_calls: Vec<ModelCall>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum RequestPurpose {
    Compaction,
    WebFetch,
    WebSearch,
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Location {
    /// `None` for this machine.
    pub host: Option<String>,
    pub directory: String,
    pub branch: Option<String>,
    /// `None` if there is none, or if it can't be resolved now.
    pub worktree: Option<String>,
    /// The first guess counts until a worktree is known, and never replaces one.
    pub guessed_worktree: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelCall {
    pub kind: ModelCallKind,
    pub model: Option<String>,
    /// `None` for the standard speed. A named speed can only be priced if the price has a multiplier for it.
    pub speed: Option<String>,
    /// `None` for standard routing. A named region can only be priced if the price has a multiplier for it.
    pub inference_region: Option<String>,
    pub web_searches: u64,
    pub tokens: Tokens,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ModelCallKind {
    #[default]
    Message,
    Advisor,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    /// Already counted in `output`.
    pub thinking: Option<u64>,
    pub cache_read: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.context() + self.output
    }

    /// `None` if there was no input to cache.
    pub fn cache_hit_rate(&self) -> Option<f64> {
        share(self.cache_read, self.context())
    }

    /// All that was sent to the model: new input, cache reads and cache writes.
    pub fn context(&self) -> u64 {
        self.input + self.cache_read + self.cache_write_5m + self.cache_write_1h
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub position: u64,
    /// The time of the record holding the call, which is its start until an exact one is known.
    pub called_at: Timestamp,
    pub tool: Tool,
    pub descriptor: Option<String>,
    pub input_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub kind: ToolKind,
    pub mcp_server: Option<String>,
}

/// What a tool does, whatever its agent calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ToolKind {
    Shell,
    FileRead,
    /// Also creates files.
    FileEdit,
    Search,
    Web,
    Mcp,
    /// Waits for a person to answer.
    Question,
    /// Starts one or more subagents, whether or not it waits for them.
    Subagent,
    Other,
}

impl ToolKind {
    pub fn waits_for_a_person(self) -> bool {
        match self {
            Self::Question => true,
            Self::Shell
            | Self::FileRead
            | Self::FileEdit
            | Self::Search
            | Self::Web
            | Self::Mcp
            | Self::Subagent
            | Self::Other => false,
        }
    }

    /// Whether its calls take as long as a person or a subagent does.
    pub fn waits_for_others(self) -> bool {
        match self {
            Self::Subagent => true,
            Self::Question
            | Self::Shell
            | Self::FileRead
            | Self::FileEdit
            | Self::Search
            | Self::Web
            | Self::Mcp
            | Self::Other => self.waits_for_a_person(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolStart {
    pub tool_call: String,
    pub started_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool_call: String,
    pub ended_at: Timestamp,
    pub outcome: Outcome,
    pub result_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, IntoStaticStr, VariantArray)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Outcome {
    Succeeded,
    Failed,
    Denied,
}

impl Outcome {
    /// Whether the call ran and finished.
    pub fn has_run(self) -> bool {
        match self {
            Self::Succeeded | Self::Failed => true,
            Self::Denied => false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compaction {
    pub thread: ThreadKey,
    pub id: String,
    pub occurred_at: Timestamp,
    pub triggered_by: Option<String>,
    pub tokens_before: Option<u64>,
    pub tokens_after: Option<u64>,
    pub duration_ms: Option<u64>,
}

/// The totals an agent recorded for a session at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedTotal {
    pub session: String,
    pub position: u64,
    /// The highest `ended_at` of any message seen so far in the source item, or `None` if there is no earlier message.
    /// The newest record is the one with the highest value, then the highest position. `None` counts as the oldest.
    pub latest_message_at: Option<Timestamp>,
    /// When the period that the record covers began, or `None` if it doesn't say. An agent that continues a session can
    /// start counting afresh, and then the record leaves out everything before.
    pub starts_at: Option<Timestamp>,
    /// One for each model the record names, or a single one without a model if it names none. Entries for the same
    /// model are added up.
    pub usage: Vec<RecordedUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedUsage {
    pub model: Option<String>,
    pub web_searches: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Already counted in `output_tokens`.
    pub thinking_tokens: Option<u64>,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// Already counted in `cache_write_tokens`.
    pub cache_write_5m_tokens: Option<u64>,
    pub cache_write_1h_tokens: Option<u64>,
    pub cost_nanodollars: Option<u64>,
}

named!(ModelCallKind, Outcome, RequestPurpose, StartedBy, ToolKind);

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_thread_is_serialised_like_a_group() {
        for (thread, expected) in [
            (ThreadId::Main, json!("main")),
            (ThreadId::Subagent("agent-1".to_owned()), json!({"subagent": "agent-1"})),
        ] {
            assert_eq!(serde_json::to_value(thread).unwrap(), expected);
        }
    }

    #[test]
    fn the_cache_hit_rate_is_the_share_of_all_input_read_from_the_cache() {
        let output_only = Tokens {
            output: 1_000,
            thinking: Some(400),
            ..Tokens::default()
        };
        let tokens = Tokens {
            input: 10,
            cache_read: 60,
            cache_write_5m: 20,
            cache_write_1h: 10,
            ..output_only
        };

        assert_eq!(tokens.cache_hit_rate(), Some(0.6));
        assert_eq!(tokens.total(), 1_100);
        assert_eq!(output_only.cache_hit_rate(), None);
        assert_eq!(output_only.total(), 1_000);
    }
}
