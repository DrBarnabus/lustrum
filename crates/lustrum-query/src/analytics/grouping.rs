use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

use duckdb::{Connection, Row, types::Value};
use lustrum_model::{Cost, Group, Project, Totals};

use crate::QueryError;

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

    /// Leaves only the IDs that decide the group.
    fn deciding(self, subject: Subject) -> Subject {
        let Subject {
            session_id,
            thread_id,
            location_id,
            skill_id,
            model_id,
        } = subject;
        let nothing = Subject::default();
        match self {
            Self::Project => Subject { session_id, ..nothing },
            Self::Branch => Subject {
                session_id,
                location_id,
                ..nothing
            },
            Self::Model => Subject { model_id, ..nothing },
            Self::Skill => Subject { skill_id, ..nothing },
            Self::Subagent => Subject { thread_id, ..nothing },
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
            Self::Subagent => Group::SubagentType(row.get(1)?),
        })
    }
}

/// What some usage or work belongs to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Subject {
    pub session_id: Option<i64>,
    pub thread_id: Option<i64>,
    pub location_id: Option<i64>,
    pub skill_id: Option<i64>,
    pub model_id: Option<i64>,
}

pub struct Groups {
    grouping: Grouping,
    by_subject: HashMap<Subject, Group>,
}

impl Groups {
    pub fn find(
        connection: &Connection,
        grouping: Grouping,
        subjects: impl Iterator<Item = Subject>,
    ) -> Result<Self, QueryError> {
        let subjects: HashSet<_> = subjects.map(|subject| grouping.deciding(subject)).collect();
        let subjects: Vec<_> = subjects.into_iter().collect();
        // Thousands of NULLs take long to send, and DuckDB fills a missing list up with them.
        let ids = |id: fn(&Subject) -> Option<i64>| {
            if subjects.iter().all(|subject| id(subject).is_none()) {
                return Value::Null;
            }
            id_list(subjects.iter().map(id))
        };
        let query = format!(
            "SELECT {}, number FROM (
                 SELECT unnest($1::BIGINT[]) AS session_id, unnest($2::BIGINT[]) AS thread_id,
                        unnest($3::BIGINT[]) AS location_id, unnest($4::BIGINT[]) AS skill_id,
                        unnest($5::BIGINT[]) AS model_id, unnest(range($6::BIGINT)) AS number
             ) AS fact {}",
            grouping.columns(),
            grouping.joins()
        );
        let mut statement = connection.prepare(&query)?;
        let mut rows = statement.query([
            ids(|subject| subject.session_id),
            ids(|subject| subject.thread_id),
            ids(|subject| subject.location_id),
            ids(|subject| subject.skill_id),
            ids(|subject| subject.model_id),
            Value::BigInt(subjects.len() as i64),
        ])?;
        let mut by_subject = HashMap::with_capacity(subjects.len());
        while let Some(row) = rows.next()? {
            if let Some(&subject) = subjects.get(row.get::<_, usize>(grouping.column_count())?) {
                by_subject.insert(subject, grouping.group(row)?);
            }
        }
        Ok(Self { grouping, by_subject })
    }

    pub fn of(&self, subject: Subject) -> Result<&Group, QueryError> {
        let group = self.by_subject.get(&self.grouping.deciding(subject));
        group.ok_or(QueryError::GroupNotFound)
    }
}

pub fn id_list(ids: impl Iterator<Item = Option<i64>>) -> Value {
    Value::List(ids.map(|id| id.map_or(Value::Null, Value::BigInt)).collect())
}

pub fn project(row: &Row<'_>) -> duckdb::Result<Option<Project>> {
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
