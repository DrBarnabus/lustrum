use serde::{Deserialize, Serialize};

use crate::{BucketSize, Filter, FirstOf, NamedSession, Outcome, Period, SessionKey, ThreadId, Timestamp, ToolTotals};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolRequest {
    pub filter: Filter,
    pub name: String,
    pub descriptor: DescriptorChoice,
    pub descriptors_by: DescriptorOrder,
    pub calls: CallList,
}

/// Which calls of the tool the totals, the trend and the list of calls are of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescriptorChoice {
    Any,
    Without,
    Only(String),
}

/// The largest first. Descriptors without a value come last, and equal ones start with the most called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DescriptorOrder {
    Calls,
    FailureRate,
    P50,
    P95,
    TotalTime,
}

/// Equal calls start with the latest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallList {
    /// Those that ran and finished, the slowest first.
    Slowest,
    /// The latest first, as are the denied ones.
    Failed,
    Denied,
    /// Those that ran and finished and whose result's size is known, the largest first.
    LargestResults,
}

/// All of it is empty for a tool that wasn't called.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDetail {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    pub totals: ToolTotals,
    pub over_time: ToolSeries,
    /// Always of the whole tool, whichever descriptor was chosen. The calls without one count as one.
    pub descriptors: FirstOf<DescriptorRow>,
    pub calls: FirstOf<ListedCall>,
    /// Each session of the calls that are listed, in the order of their keys.
    pub sessions: Vec<NamedSession>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DescriptorRow {
    /// `None` for the calls without one.
    pub descriptor: Option<String>,
    pub totals: ToolTotals,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolSeries {
    pub bucket_size: BucketSize,
    /// In order, including those without any calls.
    pub buckets: Vec<ToolBucket>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolBucket {
    pub starts_at: Timestamp,
    /// Of the calls that started in the bucket.
    pub totals: ToolTotals,
}

/// A call that ran and finished, or was denied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedCall {
    pub session: SessionKey,
    pub thread: ThreadId,
    /// The agent's own ID for the call.
    pub id: String,
    pub descriptor: Option<String>,
    pub started_at: Timestamp,
    pub outcome: Outcome,
    /// `None` for a denied call, as is `result_bytes`.
    pub elapsed_ms: Option<u64>,
    /// If not, the time may include waiting for permission or for earlier calls.
    pub has_exact_start: bool,
    pub result_bytes: Option<u64>,
}
