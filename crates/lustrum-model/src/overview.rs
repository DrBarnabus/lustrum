use serde::{Deserialize, Serialize};

use crate::{Cost, Filter, Group, Period, Timestamp, Totals, Usage};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewRequest {
    pub filter: Filter,
    pub stack_by: StackBy,
    /// If the period includes this moment, the one before it is only compared up to the same time of day.
    pub now: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackBy {
    Model,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overview {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    pub totals: Totals,
    /// `None` if there is no data that far back.
    pub previous: Option<PreviousPeriod>,
    pub cost_over_time: CostSeries,
    /// By branch if the filter names exactly one project, and otherwise by project.
    pub by_project: Vec<BreakdownRow>,
    pub by_model: Vec<BreakdownRow>,
    /// The main threads have a row of their own.
    pub by_subagent: Vec<BreakdownRow>,
    pub activity: ActivityHeatmap,
    pub concurrent_sessions: ConcurrentSessions,
}

/// As many days just before the period, or those of them that match the days that have begun.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousPeriod {
    pub period: Period,
    /// When the clocks first showed the present time of day on the last date, or skipped it. Nothing from then on is
    /// counted. `None` if the last date is counted in full.
    pub stops_at: Option<Timestamp>,
    pub totals: Totals,
}

/// Rows with the highest cost come first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreakdownRow {
    pub group: Group,
    pub usage: Usage,
    /// A session can be in several rows.
    pub sessions: u64,
}

/// The first and last week or month cover only the days that are in the period. Weeks start on Monday.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BucketSize {
    Hour,
    Day,
    Week,
    Month,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostSeries {
    pub bucket_size: BucketSize,
    /// In order, including those without any usage.
    pub buckets: Vec<CostBucket>,
    /// The highest total cost first.
    pub stacks: Vec<CostStack>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostBucket {
    pub starts_at: Timestamp,
    pub cost: Cost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostStack {
    pub group: Group,
    /// One for each bucket.
    pub costs: Vec<Cost>,
}

/// Active time by local weekday, from Monday, and hour.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityHeatmap {
    pub active_ms: [[u64; 24]; 7],
}

/// The most sessions that were active at the same moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConcurrentSessions {
    /// Always an hour or a day.
    pub bucket_size: BucketSize,
    /// In order, including those without any activity.
    pub peaks: Vec<SessionPeak>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPeak {
    pub starts_at: Timestamp,
    pub sessions: u64,
}
