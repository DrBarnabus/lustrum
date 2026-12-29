use serde::{Deserialize, Serialize};

use crate::{Finding, FirstOf, Outcome, SessionRow, StartedBy, ThreadId, Timestamp, ToolRow, Usage, share};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRequest {
    /// The agent's own ID for it.
    pub id: String,
    /// If several agents have a session with that ID, `None` stands for the one with the latest event.
    #[serde(default)]
    pub agent_type: Option<String>,
    /// Whether to read what is new in the session's transcripts before answering.
    #[serde(default)]
    pub sync: bool,
}

/// Everything about one session, for all time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDetail {
    pub summary: SessionRow,
    /// Whether everything is included that the session's transcripts held when it was asked for, or `None` if no sync was
    /// asked for. `false` if one couldn't be done in time.
    ///
    /// This says nothing about a source that has only just got its first transcript of the session, unless no other source
    /// has one either, nor about a last line that hasn't been written to its end. Nor does it about sources that were
    /// removed from the configuration, which nobody reads any more.
    ///
    /// After a restart of the service, it can also be `true` without what is new in a source that was added back to the
    /// configuration or got another folder, until that source has been read.
    pub is_synced: Option<bool>,
    /// The session's last event.
    pub ended_at: Option<Timestamp>,
    pub client_version: Option<String>,
    /// That of the main thread. If there are several, one that still exists is preferred, and then the one with the
    /// latest event.
    pub transcript: Option<TranscriptLocation>,
    /// That of the main thread.
    pub context_tokens: Option<u64>,
    /// The active time of each subagent, added up although they overlap.
    pub combined_subagent_ms: u64,
    /// The cost that the agent recorded for the session, less the computed one. `None` unless the record covers all of
    /// the session, and every call has a price that the agent knows.
    pub unattributed_nanodollars: Option<i64>,
    /// The most calls first.
    pub tools: Vec<ToolRow>,
    /// The main thread first, and then in the order they began. Has every one that is known, even if it did nothing yet.
    pub threads: Vec<ThreadDetail>,
    /// What was inefficient, in the order of [`Finding::compare`].
    pub findings: FirstOf<Finding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptLocation {
    pub source: String,
    pub path: String,
    /// It has gone from there, but what was read from it is kept.
    pub expired: bool,
}

/// Its lists are in the order of time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadDetail {
    pub thread: ThreadId,
    pub subagent_type: Option<String>,
    /// That of its latest message, or the one it was started with if no message names any.
    pub model: Option<String>,
    /// As for the model.
    pub effort: Option<String>,
    pub depth: Option<u32>,
    /// `None` for the main thread, and for a subagent if it isn't known.
    pub parent: Option<ThreadId>,
    /// The agent's own ID for the call.
    pub spawning_tool_call: Option<String>,
    pub started_at: Option<Timestamp>,
    pub ended_at: Option<Timestamp>,
    pub active_ms: u64,
    /// When it was working, in order. No two overlap or touch, and together they last `active_ms`.
    pub worked: Vec<TimeSpan>,
    pub usage: Usage,
    /// Includes every subagent that it is known to have started, and those that they started.
    pub usage_with_subagents: Usage,
    pub context_tokens: Option<u64>,
    pub turns: Vec<TurnDetail>,
    /// If a session has too many for one answer, only those that aren't finished, took longest or had the largest results.
    pub tool_calls: Vec<ToolCallDetail>,
    /// How many of its calls aren't listed.
    pub unlisted_tool_calls: u64,
    pub compactions: Vec<CompactionDetail>,
    /// One for each message whose size is known.
    pub context_over_time: Vec<ContextSize>,
}

/// From `start` up to, but without, `end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSpan {
    pub start: Timestamp,
    pub end: Timestamp,
}

impl ThreadDetail {
    /// `None` if the session's cost isn't known or is zero.
    pub fn share_of_cost(&self, session: &Usage) -> Option<f64> {
        share(self.usage_with_subagents.cost.nanodollars?, session.cost.nanodollars?)
    }

    /// `None` if the session used no tokens.
    pub fn share_of_tokens(&self, session: &Usage) -> Option<f64> {
        share(self.usage_with_subagents.tokens.total(), session.tokens.total())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnDetail {
    pub id: String,
    pub started_by: Option<StartedBy>,
    pub started_at: Option<Timestamp>,
    /// The last that is known to have happened in it.
    pub ended_at: Option<Timestamp>,
    /// That of its messages.
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCallDetail {
    /// The agent's own ID for the call.
    pub id: String,
    /// The name of one of the session's tools.
    pub tool: String,
    pub descriptor: Option<String>,
    pub started_at: Timestamp,
    /// If not, the time may include waiting for permission or for earlier calls.
    pub has_exact_start: bool,
    pub ended_at: Option<Timestamp>,
    /// `None` if it hasn't finished.
    pub outcome: Option<Outcome>,
    pub input_bytes: Option<u64>,
    pub result_bytes: Option<u64>,
}

impl ToolCallDetail {
    /// `None` unless the call ran and finished.
    pub fn elapsed_ms(&self) -> Option<u64> {
        self.outcome.filter(|outcome| outcome.has_run())?;
        Some(u64::try_from(self.ended_at? - self.started_at).unwrap_or(0))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionDetail {
    pub id: String,
    pub occurred_at: Timestamp,
    pub triggered_by: Option<String>,
    pub tokens_before: Option<u64>,
    pub tokens_after: Option<u64>,
    pub duration_ms: Option<u64>,
}

/// What a message had in its context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSize {
    pub occurred_at: Timestamp,
    pub tokens: u64,
}
