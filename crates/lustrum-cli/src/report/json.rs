//! What `report --json` prints. It is converted from the model's types, so that a change to the protocol doesn't change
//! it by itself.
//!
//! Dates are local to `time_zone`.

use std::collections::{HashMap, HashSet};

use lustrum_model as model;
use serde::Serialize;

use crate::{
    filters::Chosen,
    output::List,
    project::Project,
    selection::Selection,
    spent::Spent,
    tool_calls::{ToolTotals, kind_name},
};

#[derive(Debug, Serialize)]
pub struct Report {
    pub by: String,
    #[serde(flatten)]
    pub selection: Selection,
    #[serde(flatten)]
    pub numbers: Numbers,
    /// Names that two projects of the rows share, shown or not.
    #[serde(skip)]
    pub shared_names: HashSet<String>,
    #[serde(skip)]
    pub days_left_out: u64,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Numbers {
    Usage {
        cost_basis: &'static str,
        totals: Usage,
        rows: List<UsageRow>,
        /// How many of the unpriced tokens are in rows that aren't in `rows`.
        omitted_unpriced_tokens: u64,
    },
    Tools {
        totals: ToolTotals,
        rows: List<ToolRow>,
    },
}

#[derive(Debug, Serialize)]
pub struct UsageRow {
    #[serde(flatten)]
    pub group: Group,
    #[serde(flatten)]
    pub totals: Usage,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Group {
    Day {
        day: String,
    },
    Project {
        project: Option<Project>,
    },
    Branch {
        project: Option<Project>,
        branch: Option<String>,
    },
    Model {
        model: Option<String>,
    },
    Skill {
        skill: Option<String>,
    },
    Subagent {
        /// `None` for the main thread.
        subagent: Option<Subagent>,
    },
}

#[derive(Debug, Serialize)]
pub struct Subagent {
    /// `None` if it isn't known.
    #[serde(rename = "type")]
    pub kind: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Usage {
    #[serde(flatten)]
    pub spent: Spent,
    pub sessions: u64,
    pub active_ms: u64,
}

#[derive(Debug, Serialize)]
pub struct ToolRow {
    pub tool: String,
    pub kind: &'static str,
    pub mcp_server: Option<String>,
    #[serde(flatten)]
    pub totals: ToolTotals,
}

impl Report {
    pub fn new(
        by: String,
        report: model::Report,
        chosen: Chosen,
        is_importing: bool,
        limit: usize,
        keeps_empty_days: bool,
    ) -> Self {
        let mut shared_names = HashSet::new();
        let mut days_left_out = 0;
        let (period, numbers) = match report {
            model::Report::Usage(model::UsageReport {
                period,
                total,
                mut rows,
            }) => {
                if by == "day" && !keeps_empty_days {
                    let all = rows.len();
                    rows.retain(|row| {
                        has_usage(
                            row.totals.usage.tokens.total(),
                            row.totals.sessions,
                            row.totals.active_ms,
                        )
                    });
                    days_left_out = (all - rows.len()) as u64;
                }
                let count = rows.len();
                // The latest days are the ones that matter, and the largest of anything else come first.
                let skipped = if by == "day" { count.saturating_sub(limit) } else { 0 };
                shared_names = shared_names_of(&rows);
                let unpriced = |row: &model::UsageRow| row.totals.usage.cost.unpriced_tokens;
                let shown = rows.iter().skip(skipped).take(limit).map(unpriced).sum::<u64>();
                let omitted_unpriced_tokens = rows.iter().map(unpriced).sum::<u64>() - shown;
                let items = rows.into_iter().skip(skipped).take(limit).map(usage_row_of).collect();
                let numbers = Numbers::Usage {
                    cost_basis: "api_equivalent",
                    totals: usage_of(total),
                    rows: List::new(count as u64, items),
                    omitted_unpriced_tokens,
                };
                (period, numbers)
            }
            model::Report::Tools(model::ToolReport { period, total, rows }) => {
                let numbers = Numbers::Tools {
                    totals: ToolTotals::of(total),
                    rows: List::new(
                        rows.len() as u64,
                        rows.into_iter().take(limit).map(tool_row_of).collect(),
                    ),
                };
                (period, numbers)
            }
        };
        Self {
            by,
            selection: Selection::new(chosen, period, is_importing),
            numbers,
            shared_names,
            days_left_out,
        }
    }

    pub fn is_empty(&self) -> bool {
        match &self.numbers {
            Numbers::Usage { totals, .. } => !has_usage(totals.spent.total_tokens, totals.sessions, totals.active_ms),
            Numbers::Tools { totals, .. } => totals.calls == 0,
        }
    }
}

fn has_usage(tokens: u64, sessions: u64, active_ms: u64) -> bool {
    tokens > 0 || sessions > 0 || active_ms > 0
}

fn shared_names_of(rows: &[model::UsageRow]) -> HashSet<String> {
    let mut first = HashMap::new();
    let projects = rows.iter().filter_map(|row| match &row.group {
        model::Group::Project(project) | model::Group::Branch { project, .. } => project.as_ref(),
        _ => None,
    });
    projects
        .filter(|project| *first.entry(&project.display_name).or_insert(*project) != *project)
        .map(|project| project.display_name.clone())
        .collect()
}

fn usage_row_of(row: model::UsageRow) -> UsageRow {
    let model::UsageRow { group, totals } = row;
    UsageRow {
        group: group_of(group),
        totals: usage_of(totals),
    }
}

fn group_of(group: model::Group) -> Group {
    match group {
        model::Group::Day(day) => Group::Day { day: day.to_string() },
        model::Group::Project(project) => Group::Project {
            project: project.as_ref().map(Project::of),
        },
        model::Group::Branch { project, branch } => Group::Branch {
            project: project.as_ref().map(Project::of),
            branch,
        },
        model::Group::Model(model) => Group::Model { model },
        model::Group::Skill(skill) => Group::Skill { skill },
        model::Group::MainThread => Group::Subagent { subagent: None },
        model::Group::SubagentType(kind) => Group::Subagent {
            subagent: Some(Subagent { kind }),
        },
    }
}

fn usage_of(totals: model::Totals) -> Usage {
    let model::Totals {
        usage,
        sessions,
        active_ms,
    } = totals;
    Usage {
        spent: Spent::of(usage),
        sessions,
        active_ms,
    }
}

fn tool_row_of(row: model::ToolRow) -> ToolRow {
    let model::ToolRow {
        tool: model::Tool { name, kind, mcp_server },
        totals,
    } = row;
    ToolRow {
        tool: name,
        kind: kind_name(kind),
        mcp_server,
        totals: ToolTotals::of(totals),
    }
}
