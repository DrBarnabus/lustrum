//! What `report --json` prints. It is converted from the model's types, so that a change to the protocol doesn't change
//! it by itself.
//!
//! Dates are local to `time_zone`.

use std::collections::{HashMap, HashSet};

use lustrum_model as model;
use serde::Serialize;

use crate::filters::Chosen;

const NANODOLLARS_PER_DOLLAR: f64 = 1e9;

#[derive(Debug, Serialize)]
pub struct Report {
    pub by: String,
    /// `None` if a date is left open and nothing has been recorded.
    pub period: Option<Period>,
    pub time_zone: String,
    pub filter: Filter,
    /// Numbers can then be too low.
    pub is_importing: bool,
    #[serde(flatten)]
    pub numbers: Numbers,
    /// Names that two projects of the rows share, shown or not.
    #[serde(skip)]
    pub shared_names: HashSet<String>,
}

#[derive(Debug, Serialize)]
pub struct Period {
    pub first: String,
    pub last: String,
}

/// An empty list is no condition, and `null` in one stands for what has no such value or whose isn't known.
#[derive(Debug, Serialize)]
pub struct Filter {
    pub projects: Vec<Option<Project>>,
    pub branches: Vec<Option<String>>,
    pub worktrees: Vec<Option<String>>,
    pub models: Vec<Option<String>>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub name: String,
    pub path: String,
    /// `None` for this machine.
    pub host: Option<String>,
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

/// The rows that are shown, and how many there are in all.
#[derive(Debug, Serialize)]
pub struct List<T> {
    pub total: u64,
    pub items: Vec<T>,
}

impl<T> List<T> {
    pub fn omitted(&self) -> u64 {
        self.total.saturating_sub(self.items.len() as u64)
    }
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
    /// `None` if there was usage and none of it could be priced.
    pub cost_usd: Option<f64>,
    /// The tokens of the calls that aren't in `cost_usd`.
    pub unpriced_tokens: u64,
    pub total_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Already counted in `output_tokens`. `None` if no call says.
    pub thinking_tokens: Option<u64>,
    pub cache_read_tokens: u64,
    pub cache_write_5m_tokens: u64,
    pub cache_write_1h_tokens: u64,
    /// From 0 to 1, or `None` without input.
    pub cache_hit_rate: Option<f64>,
    pub sessions: u64,
    pub active_ms: u64,
    #[serde(skip)]
    pub cost_nanodollars: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct ToolRow {
    pub tool: String,
    pub kind: &'static str,
    pub mcp_server: Option<String>,
    #[serde(flatten)]
    pub totals: ToolTotals,
}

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
    /// Whether some time may include waiting for permission or for earlier calls.
    pub may_include_waiting: bool,
    pub result_bytes: Option<u64>,
    pub largest_result_bytes: Option<u64>,
}

impl Report {
    pub fn new(by: String, report: model::Report, chosen: Chosen, is_importing: bool, limit: usize) -> Self {
        let Chosen { filter, projects, .. } = chosen;
        let model::Filter {
            dates: _,
            time_zone,
            projects: keys,
            models,
            sources,
            branches,
            worktrees,
        } = filter;
        let mut projects = projects.iter();
        let projects = keys
            .iter()
            .map(|key| key.as_ref().and_then(|_| projects.next()).map(project_of))
            .collect();
        let mut shared_names = HashSet::new();
        let (period, numbers) = match report {
            model::Report::Usage(model::UsageReport { period, total, rows }) => {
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
                    rows: List {
                        total: count as u64,
                        items,
                    },
                    omitted_unpriced_tokens,
                };
                (period, numbers)
            }
            model::Report::Tools(model::ToolReport { period, total, rows }) => {
                let numbers = Numbers::Tools {
                    totals: tool_totals_of(total),
                    rows: List {
                        total: rows.len() as u64,
                        items: rows.into_iter().take(limit).map(tool_row_of).collect(),
                    },
                };
                (period, numbers)
            }
        };
        Self {
            by,
            period: period.map(|model::Period { first, last }| Period {
                first: first.to_string(),
                last: last.to_string(),
            }),
            time_zone,
            filter: Filter {
                projects,
                branches,
                worktrees,
                models,
                sources,
            },
            is_importing,
            numbers,
            shared_names,
        }
    }

    pub fn is_empty(&self) -> bool {
        match &self.numbers {
            Numbers::Usage { totals, .. } => totals.total_tokens == 0 && totals.sessions == 0 && totals.active_ms == 0,
            Numbers::Tools { totals, .. } => totals.calls == 0,
        }
    }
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

fn project_of(project: &model::Project) -> Project {
    Project {
        name: project.display_name.clone(),
        path: project.root_path.clone(),
        host: project.host.clone(),
    }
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
            project: project.as_ref().map(project_of),
        },
        model::Group::Branch { project, branch } => Group::Branch {
            project: project.as_ref().map(project_of),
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
        usage: model::Usage { cost, tokens },
        sessions,
        active_ms,
    } = totals;
    let model::Cost {
        nanodollars,
        unpriced_tokens,
    } = cost;
    Usage {
        cost_usd: nanodollars.map(|nanodollars| nanodollars as f64 / NANODOLLARS_PER_DOLLAR),
        unpriced_tokens,
        total_tokens: tokens.total(),
        input_tokens: tokens.input,
        output_tokens: tokens.output,
        thinking_tokens: tokens.thinking,
        cache_read_tokens: tokens.cache_read,
        cache_write_5m_tokens: tokens.cache_write_5m,
        cache_write_1h_tokens: tokens.cache_write_1h,
        cache_hit_rate: tokens.cache_hit_rate(),
        sessions,
        active_ms,
        cost_nanodollars: nanodollars,
    }
}

fn tool_row_of(row: model::ToolRow) -> ToolRow {
    let model::ToolRow {
        tool: model::Tool { name, kind, mcp_server },
        totals,
    } = row;
    ToolRow {
        tool: name,
        kind: tool_kind_of(kind),
        mcp_server,
        totals: tool_totals_of(totals),
    }
}

fn tool_kind_of(kind: model::ToolKind) -> &'static str {
    match kind {
        model::ToolKind::Shell => "shell",
        model::ToolKind::FileRead => "file_read",
        model::ToolKind::FileEdit => "file_edit",
        model::ToolKind::Search => "search",
        model::ToolKind::Web => "web",
        model::ToolKind::Mcp => "mcp",
        model::ToolKind::Question => "question",
        model::ToolKind::Subagent => "subagent",
        model::ToolKind::Other => "other",
    }
}

fn tool_totals_of(totals: model::ToolTotals) -> ToolTotals {
    let model::ToolTotals {
        calls,
        succeeded,
        failed,
        denied,
        time,
        results,
    } = totals;
    ToolTotals {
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
        may_include_waiting: time.is_some_and(|time| time.exactly_timed_calls < succeeded + failed),
        result_bytes: results.map(|results| results.total_bytes),
        largest_result_bytes: results.map(|results| results.largest_bytes),
    }
}
