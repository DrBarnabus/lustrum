//! What was inefficient in a session, by fixed rules that look only at the session itself.

mod detector;
mod rules;
#[cfg(test)]
mod tests;

use std::cmp::{Ordering, Reverse};

use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use crate::{SessionKey, ThreadId, Timestamp, named::named};
pub use detector::{CallFacts, CompactionFacts, Detector, MissedCache, StepFacts};

/// This many are a finding.
pub const FAILURES_IN_A_ROW: u64 = 3;
/// More is a finding.
pub const LARGEST_RESULT_BYTES: u64 = 100_000;
/// This many with results of the same size are a finding.
pub const READS_WITHOUT_AN_EDIT: u64 = 4;
/// Less is a finding.
pub const LOWEST_CACHE_HIT_PERCENT: u64 = 50;
/// Only messages with a larger context are judged by their cache hit rate.
pub const JUDGED_CONTEXT_TOKENS: u64 = 100_000;
/// This many are a finding.
pub const COMPACTIONS_IN_A_SESSION: u64 = 2;
/// More is a finding.
pub const LONGEST_CALL_MS: u64 = 2 * 60_000;

/// Of one finding.
pub const MOST_INVOLVED: usize = 20;

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, IntoStaticStr, VariantArray,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Rule {
    RepeatedFailure,
    OversizedResult,
    RepeatedRead,
    LowCacheHit,
    ContextPressure,
    SlowTool,
}

named!(Rule);

impl Rule {
    /// What the rule looks for, as clients show it.
    pub fn description(self) -> &'static str {
        match self {
            Self::RepeatedFailure => {
                "Calls of one tool with the same descriptor failed several times, with no success of such a call in between."
            }
            Self::OversizedResult => "A tool returned a very large result. Images that were read don't count.",
            Self::RepeatedRead => {
                "One file was read several times with results of the same size and no edit in between."
            }
            Self::LowCacheHit => "Messages with a large context read little of it from the cache.",
            Self::ContextPressure => "There was more than one compaction in the session.",
            Self::SlowTool => "A tool call ran for a long time.",
        }
    }

    /// Whether it can tell what could have been saved.
    pub fn has_cost(self) -> bool {
        self == Self::LowCacheHit
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub session: SessionKey,
    /// `None` if it is about the session as a whole.
    pub thread: Option<ThreadId>,
    pub evidence: Evidence,
    /// When the first of what is involved began.
    pub first_at: Timestamp,
    /// When the last of it began.
    pub last_at: Timestamp,
    /// In the order of time, and never empty. If there are more than [`MOST_INVOLVED`], those that weigh most: the largest
    /// results, the slowest calls, the messages with the most tokens that weren't read from the cache, or else the first.
    /// [`Evidence::count`] is how many there are.
    pub involved: Vec<Involved>,
    /// The most that could have been saved. `None` if the rule can't tell, or if the price of anything involved isn't
    /// known.
    pub avoidable_nanodollars: Option<u64>,
}

/// A tool call, a message or a compaction, depending on the rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Involved {
    pub thread: ThreadId,
    /// The agent's own ID for it.
    pub id: String,
    pub occurred_at: Timestamp,
}

/// Which rule found something, and the numbers that it went by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Evidence {
    /// Calls of one tool with the same descriptor that failed one after another, whatever else was called in between.
    /// Those that were denied or haven't finished don't count, and don't end the row.
    RepeatedFailure {
        tool: String,
        descriptor: Option<String>,
        failures: u64,
    },
    /// Every such result of one tool in a thread. Reads of image files are left out, because the size of an image is that of
    /// its encoded text, which says little about how many tokens it takes. Images from any other tool count.
    OversizedResult {
        tool: String,
        results: u64,
        largest_bytes: u64,
        total_bytes: u64,
    },
    /// Successful reads of one file in a thread that all gave a result of the same size, while no tool for editing files
    /// changed it in any thread. Reads of another size in between are likely of another part of it, or of what a shell
    /// command or an MCP server made of it, and neither count nor matter.
    RepeatedRead {
        path: String,
        reads: u64,
        /// Of each one.
        result_bytes: u64,
    },
    /// Every such message of a thread. The tokens are those of all their steps, without advisor calls.
    LowCacheHit {
        messages: u64,
        cache_read_tokens: u64,
        /// The rest of the context: new input and cache writes.
        uncached_tokens: u64,
        /// How many of the messages began over 5 minutes after the one before them, when the thread's latest write to the
        /// cache was for 5 minutes. A long answer or tool call is part of that time.
        after_5m_lifetime: u64,
        /// The same for an hour.
        after_1h_lifetime: u64,
    },
    /// Every compaction of the session.
    ContextPressure {
        compactions: u64,
        /// How many of them were of a subagent's context.
        in_subagents: u64,
        /// `None` if no size is known.
        largest_tokens_before: Option<u64>,
    },
    /// Every such call in a thread of one tool with the same descriptor. Tools that wait for a person or a subagent are
    /// left out.
    SlowTool {
        tool: String,
        descriptor: Option<String>,
        calls: u64,
        longest_ms: u64,
        total_ms: u64,
    },
}

impl Evidence {
    pub fn rule(&self) -> Rule {
        match self {
            Self::RepeatedFailure { .. } => Rule::RepeatedFailure,
            Self::OversizedResult { .. } => Rule::OversizedResult,
            Self::RepeatedRead { .. } => Rule::RepeatedRead,
            Self::LowCacheHit { .. } => Rule::LowCacheHit,
            Self::ContextPressure { .. } => Rule::ContextPressure,
            Self::SlowTool { .. } => Rule::SlowTool,
        }
    }

    /// How many calls, messages or compactions are involved, including those that a finding doesn't list.
    pub fn count(&self) -> u64 {
        match self {
            Self::RepeatedFailure { failures: count, .. }
            | Self::OversizedResult { results: count, .. }
            | Self::RepeatedRead { reads: count, .. }
            | Self::LowCacheHit { messages: count, .. }
            | Self::ContextPressure { compactions: count, .. }
            | Self::SlowTool { calls: count, .. } => *count,
        }
    }

    /// The name of the tool whose calls are involved. `None` if the rule looks at more than one, or at none.
    pub fn tool(&self) -> Option<&str> {
        match self {
            Self::RepeatedFailure { tool, .. } | Self::OversizedResult { tool, .. } | Self::SlowTool { tool, .. } => {
                Some(tool)
            }
            Self::RepeatedRead { .. } | Self::LowCacheHit { .. } | Self::ContextPressure { .. } => None,
        }
    }
}

impl Finding {
    /// Puts the one that matters most first: by what could have been saved, with those that can't tell last, then by
    /// count, then the latest. No two findings are equal, so the order never depends on the one they were found in.
    pub fn compare(&self, other: &Self) -> Ordering {
        let numbers = |finding: &Self| {
            let count = finding.evidence.count();
            (
                Reverse(finding.avoidable_nanodollars),
                Reverse(count),
                Reverse(finding.last_at),
                finding.evidence.rule(),
            )
        };
        numbers(self)
            .cmp(&numbers(other))
            .then_with(|| self.session.cmp(&other.session))
            .then_with(|| self.first_involved().cmp(&other.first_involved()))
    }

    fn first_involved(&self) -> Option<(&ThreadId, &str)> {
        self.involved.first().map(|first| (&first.thread, first.id.as_str()))
    }
}
