use serde::{Deserialize, Serialize};

use crate::{Filter, Period, Project, Timestamp, Totals, Usage};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionsRequest {
    pub filter: Filter,
    pub sort_by: SessionColumn,
    pub direction: Direction,
    /// How many sessions come before the page.
    pub offset: u32,
    /// The most sessions that the page can have.
    pub limit: u32,
    /// Whether to work out `totals` as well, which takes longer.
    pub with_totals: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum SessionColumn {
    Title,
    Project,
    Branches,
    StartedAt,
    ActiveMs,
    Cost,
    Tokens,
    CacheHitRate,
    ToolCalls,
    FailedToolCalls,
    Subagents,
}

impl SessionColumn {
    pub const ALL: &[Self] = <Self as strum::VariantArray>::VARIANTS;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Ascending,
    Descending,
}

/// A part of the sessions that count: those in which a message or client request that passes the filter started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPage {
    /// `None` if the filter leaves a date open and nothing has been recorded.
    pub period: Option<Period>,
    /// How many there are on all pages.
    pub total: u64,
    /// Those that a report has with the same filter, or `None` if they weren't asked for. Their active time includes work
    /// that goes on into the period, even of sessions that don't count.
    pub totals: Option<Totals>,
    /// In the order asked for, whatever the direction with unknown values last. Those with equal values start with the
    /// latest to begin.
    pub rows: Vec<SessionRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SessionKey {
    pub agent_type: String,
    /// The agent's own ID for it.
    pub id: String,
}

/// Everything from `branches` on covers only what passes the filter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRow {
    pub session: SessionKey,
    pub title: Option<String>,
    pub project: Option<Project>,
    /// The session's first event, which can be before the period.
    pub started_at: Option<Timestamp>,
    /// In the order of their names, and without any that isn't known.
    pub branches: Vec<String>,
    /// Overlapping work once, but only within this session.
    pub active_ms: u64,
    pub usage: Usage,
    /// Every call, whatever became of it.
    pub tool_calls: u64,
    pub failed_tool_calls: u64,
    /// Those with a message or client request, however deeply nested.
    pub subagents: u64,
}
