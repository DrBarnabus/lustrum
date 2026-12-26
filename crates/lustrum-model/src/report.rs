use serde::{Deserialize, Serialize};

use crate::{Filter, Group, Period, Tool, Totals, share};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRequest {
    pub filter: Filter,
    pub by: Dimension,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dimension {
    Day,
    Project,
    Branch,
    Model,
    Tool,
    Skill,
    Subagent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Report {
    Usage(UsageReport),
    Tools(ToolReport),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReport {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    pub total: Totals,
    /// Days in order, including those without any usage. Anything else has the highest cost first.
    pub rows: Vec<UsageRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRow {
    pub group: Group,
    pub totals: Totals,
}

/// Has no cost, because one message can call several tools and its cost can't be divided between them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolReport {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    pub total: ToolTotals,
    /// The most calls first.
    pub rows: Vec<ToolRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolRow {
    pub tool: Tool,
    pub totals: ToolTotals,
}

/// `time` and `results` cover the calls that ran and finished, and so leave out denied and unfinished ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTotals {
    /// Every call, whatever became of it.
    pub calls: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub denied: u64,
    /// `None` if there was no such call.
    pub time: Option<ToolTime>,
    /// `None` if there was no such call, or if no result's size is known.
    pub results: Option<ResultSizes>,
}

impl ToolTotals {
    pub const ZERO: Self = Self {
        calls: 0,
        succeeded: 0,
        failed: 0,
        denied: 0,
        time: None,
        results: None,
    };

    pub fn unfinished(&self) -> u64 {
        self.calls - self.succeeded - self.failed - self.denied
    }

    /// `None` if no call ran and finished.
    pub fn failure_rate(&self) -> Option<f64> {
        failure_rate(self.succeeded, self.failed)
    }
}

pub fn failure_rate(succeeded: u64, failed: u64) -> Option<f64> {
    share(failed, succeeded + failed)
}

/// Each percentile is the time of a real call: the shortest that at least that share of the calls didn't exceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTime {
    pub total_ms: u64,
    pub p50_ms: u64,
    pub p95_ms: u64,
    /// How many of the calls have an exact start. The time of any other may include waiting for permission or for
    /// earlier calls.
    pub exactly_timed_calls: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultSizes {
    pub total_bytes: u64,
    pub largest_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_without_any_outcome_is_unfinished() {
        let totals = ToolTotals {
            calls: 10,
            succeeded: 4,
            failed: 2,
            denied: 1,
            ..ToolTotals::ZERO
        };

        assert_eq!(totals.unfinished(), 3);
        assert_eq!(ToolTotals::ZERO.unfinished(), 0);
    }
}
