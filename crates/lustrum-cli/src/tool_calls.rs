//! Tool calls as they are in the output of every command that shows them.

use lustrum_model::{self as model, Outcome, ToolKind};
use serde::Serialize;

use crate::{finding::Subagent, format};

/// The times and sizes are of the calls that ran and finished.
#[derive(Debug, Serialize)]
pub struct ToolTotals {
    pub calls: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub denied: u64,
    pub unfinished: u64,
    /// From 0 to 1, or `None` if no call ran and finished.
    pub failure_rate: Option<f64>,
    pub total_ms: Option<u64>,
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    /// How many of the timed calls have an exact start.
    pub exactly_timed_calls: Option<u64>,
    /// Of the calls with an exact start alone, as is `exact_p95_ms`.
    pub exact_p50_ms: Option<u64>,
    pub exact_p95_ms: Option<u64>,
    /// Whether some time may include waiting for permission or for earlier calls.
    pub may_include_waiting: bool,
    pub result_bytes: Option<u64>,
    pub largest_result_bytes: Option<u64>,
}

impl ToolTotals {
    pub fn of(totals: model::ToolTotals) -> Self {
        let model::ToolTotals {
            calls,
            succeeded,
            failed,
            denied,
            time,
            results,
        } = totals;
        Self {
            calls,
            succeeded,
            failed,
            denied,
            unfinished: totals.unfinished(),
            failure_rate: totals.failure_rate(),
            total_ms: time.map(|time| time.total_ms),
            p50_ms: time.map(|time| time.p50_ms),
            p95_ms: time.map(|time| time.p95_ms),
            exactly_timed_calls: time.map(|time| time.exactly_timed_calls),
            exact_p50_ms: time.and_then(|time| time.exact_p50_ms),
            exact_p95_ms: time.and_then(|time| time.exact_p95_ms),
            may_include_waiting: time.is_some_and(|time| time.exactly_timed_calls < succeeded + failed),
            result_bytes: results.map(|results| results.total_bytes),
            largest_result_bytes: results.map(|results| results.largest_bytes),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Call {
    /// The agent's own ID for the call.
    pub id: String,
    pub tool: String,
    pub descriptor: Option<String>,
    /// `false` for a shell command whose program isn't certain, which has a `descriptor` of `None`.
    pub is_descriptor_known: bool,
    /// `None` for the main thread.
    pub subagent: Option<Subagent>,
    pub started_at: Option<String>,
    /// `succeeded`, `failed` or `denied`, or `None` if it hasn't finished.
    pub outcome: Option<&'static str>,
    pub elapsed_ms: Option<u64>,
    pub may_include_waiting: bool,
    pub result_bytes: Option<u64>,
    #[serde(skip)]
    pub started: i64,
}

pub fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Succeeded => "succeeded",
        Outcome::Failed => "failed",
        Outcome::Denied => "denied",
    }
}

pub fn kind_name(kind: ToolKind) -> &'static str {
    match kind {
        ToolKind::Shell => "shell",
        ToolKind::FileRead => "file_read",
        ToolKind::FileEdit => "file_edit",
        ToolKind::Search => "search",
        ToolKind::Web => "web",
        ToolKind::Mcp => "mcp",
        ToolKind::Question => "question",
        ToolKind::Subagent => "subagent",
        ToolKind::Other => "other",
    }
}

/// A time in text output, with the mark that [`format::MAY_INCLUDE_WAITING`] explains.
pub fn time(milliseconds: Option<u64>, may_include_waiting: bool) -> String {
    let mark = if may_include_waiting { "*" } else { "" };
    milliseconds.map_or_else(|| "-".to_owned(), |time| format!("{}{mark}", format::duration(time)))
}

pub fn size(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "-".to_owned(), format::size)
}
