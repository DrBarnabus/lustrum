use serde::{Deserialize, Serialize};

use crate::{BucketSize, Filter, SessionKey, ThreadId, Timestamp, ToolReport, ToolTotals};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolsRequest {
    pub filter: Filter,
    #[serde(default)]
    pub selected: Option<SelectedTool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectedTool {
    pub name: String,
    /// `None` for every call of the tool, with a descriptor or without.
    #[serde(default)]
    pub descriptor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tools {
    pub report: ToolReport,
    /// `None` if no tool was selected.
    pub selected: Option<ToolDetail>,
}

/// `totals`, `over_time` and `slowest` cover the selected descriptor, or the whole tool if none was selected. All of it
/// is empty for a tool that wasn't called.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDetail {
    pub totals: ToolTotals,
    /// How many descriptors the tool has, counting the calls without one as one. Only the most called ones have a row.
    pub descriptors: u64,
    /// Always of the whole tool, and the most calls first.
    pub by_descriptor: Vec<DescriptorRow>,
    pub over_time: ToolSeries,
    /// The slowest first. Always empty for a tool that waits for a person.
    pub slowest: Vec<SlowCall>,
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

/// A call that ran and finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlowCall {
    pub session: SessionKey,
    pub thread: ThreadId,
    /// The agent's own ID for the call.
    pub id: String,
    pub descriptor: Option<String>,
    pub started_at: Timestamp,
    pub elapsed_ms: u64,
    /// If not, the time may include waiting for permission or for earlier calls.
    pub has_exact_start: bool,
}
