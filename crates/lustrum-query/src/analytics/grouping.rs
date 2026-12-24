use std::{cmp::Reverse, collections::HashMap};

use duckdb::Row;
use lustrum_model::{Cost, Group, Project, Totals};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grouping {
    Project,
    Branch,
    Model,
    Skill,
    Subagent,
}

impl Grouping {
    pub fn columns(self) -> &'static str {
        match self {
            Self::Project => "root_path, project.host, display_name",
            Self::Branch => "root_path, project.host, display_name, nullif(branch, '')",
            Self::Model => "model.name",
            Self::Skill => "descriptor.value",
            Self::Subagent => "is_main, CASE WHEN NOT is_main THEN subagent_type END",
        }
    }

    pub fn column_count(self) -> usize {
        match self {
            Self::Project => 3,
            Self::Branch => 4,
            Self::Model | Self::Skill => 1,
            Self::Subagent => 2,
        }
    }

    /// The same groups as `columns`, but quicker to compare.
    pub fn key(self) -> &'static str {
        match self {
            Self::Project => "project.id",
            Self::Branch => "project.id, nullif(branch, '')",
            Self::Model => "model.id",
            Self::Skill => "descriptor.id",
            Self::Subagent => self.columns(),
        }
    }

    /// Joins the names to a table called `fact`.
    pub fn joins(self) -> &'static str {
        match self {
            Self::Project => {
                "LEFT JOIN session ON session.id = fact.session_id LEFT JOIN project ON project.id = session.project_id"
            }
            Self::Branch => {
                "LEFT JOIN session ON session.id = fact.session_id LEFT JOIN project ON project.id = session.project_id
                 LEFT JOIN location ON location.id = fact.location_id"
            }
            Self::Model => "LEFT JOIN model ON model.id = fact.model_id",
            Self::Skill => "LEFT JOIN descriptor ON descriptor.id = fact.skill_id",
            Self::Subagent => "LEFT JOIN thread ON thread.id = fact.thread_id",
        }
    }

    /// Reads `columns`, which must be the first ones in the row.
    pub fn group(self, row: &Row<'_>) -> duckdb::Result<Group> {
        Ok(match self {
            Self::Project => Group::Project(project(row)?),
            Self::Branch => Group::Branch {
                project: project(row)?,
                branch: row.get(3)?,
            },
            Self::Model => Group::Model(row.get(0)?),
            Self::Skill => Group::Skill(row.get(0)?),
            Self::Subagent if row.get(0)? => Group::MainThread,
            Self::Subagent => Group::Subagent(row.get(1)?),
        })
    }
}

fn project(row: &Row<'_>) -> duckdb::Result<Option<Project>> {
    let Some(root_path) = row.get(0)? else {
        return Ok(None);
    };
    let host: String = row.get(1)?;
    Ok(Some(Project {
        root_path,
        host: Some(host).filter(|host| !host.is_empty()),
        display_name: row.get(2)?,
    }))
}

pub fn sorted(groups: HashMap<Group, Totals>) -> Vec<(Group, Totals)> {
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by(|(group, totals), (other_group, other)| {
        let size = |totals: &Totals| {
            let Cost {
                nanodollars,
                unpriced_tokens,
            } = totals.usage.cost;
            let tokens = totals.usage.tokens.total();
            Reverse((
                nanodollars.unwrap_or(0),
                unpriced_tokens,
                tokens,
                totals.sessions,
                totals.active_ms,
            ))
        };
        size(totals).cmp(&size(other)).then_with(|| group.cmp(other_group))
    });
    groups
}
