use serde::{Deserialize, Serialize};

use crate::{BucketSize, Filter, Finding, FirstOf, Period, Timestamp, Tokens, report};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EfficiencyRequest {
    pub filter: Filter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Efficiency {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    pub bucket_size: BucketSize,
    /// In order, including those in which nothing happened.
    pub buckets: Vec<EfficiencyBucket>,
    /// What was inefficient in the sessions that count under the filter, in the order of [`Finding::compare`]. Each session
    /// is judged as a whole, and has the same findings as when it is asked for by itself. Those that ended before the
    /// period or began after it are left out, and so are those with nothing involved that passes the rest of the filter.
    pub findings: FirstOf<Finding>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EfficiencyBucket {
    pub starts_at: Timestamp,
    /// Shows the cache hit rate.
    pub tokens: Tokens,
    pub compactions: u64,
    /// Always the size at one of the compactions, never one between two. `None` if no size is known.
    pub median_tokens_before_compaction: Option<u64>,
    /// Of the calls that started in the bucket, as is `failed_tool_calls`.
    pub succeeded_tool_calls: u64,
    pub failed_tool_calls: u64,
}

impl EfficiencyBucket {
    /// `None` if no call ran and finished.
    pub fn failure_rate(&self) -> Option<f64> {
        report::failure_rate(self.succeeded_tool_calls, self.failed_tool_calls)
    }
}
