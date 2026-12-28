use duckdb::{Connection, params_from_iter, types::Value};
use lustrum_model::Filter;

use super::grouping::id_list;
use crate::QueryError;

/// The part of a filter that isn't about time, as temporary tables of the IDs that pass it. ID 0 stands for a value
/// that is missing.
pub struct Selection {
    has_sessions: bool,
    has_sources: bool,
    has_locations: bool,
    has_models: bool,
}

impl Selection {
    pub fn create(connection: &Connection, filter: &Filter) -> Result<Self, QueryError> {
        let selection = Self {
            has_sessions: !filter.projects.is_empty(),
            has_sources: !filter.sources.is_empty(),
            has_locations: !(filter.branches.is_empty() && filter.worktrees.is_empty()),
            has_models: !filter.models.is_empty(),
        };
        if selection.has_sessions {
            let projects = any_of(&filter.projects, |project, values| match project {
                Some(project) => {
                    values.push(Value::Text(project.root_path.clone()));
                    values.push(Value::Text(project.host.clone().unwrap_or_default()));
                    "(root_path = ? AND host = ?)"
                }
                None => "project_id IS NULL",
            });
            let from = "SELECT session.id FROM session LEFT JOIN project ON project.id = project_id";
            create(connection, "chosen_session", from, &[projects])?;
        }
        if selection.has_sources {
            let sources = any_of(&filter.sources, |source, values| {
                values.push(Value::Text(source.clone()));
                "name = ?"
            });
            create(connection, "chosen_source", "SELECT id FROM source", &[sources])?;
        }
        if selection.has_locations {
            let from = "SELECT id FROM (SELECT id, nullif(branch, '') AS branch, worktree FROM location
                                        UNION ALL SELECT 0, NULL, NULL)";
            let branches = named(&filter.branches, "branch = ?", "branch IS NULL");
            let worktrees = named(&filter.worktrees, "worktree = ?", "worktree IS NULL");
            create(connection, "chosen_location", from, &[branches, worktrees])?;
        }
        if selection.has_models {
            let from = "SELECT id FROM (SELECT id, name FROM model UNION ALL SELECT 0, NULL)";
            let models = named(&filter.models, "name = ?", "name IS NULL");
            create(connection, "chosen_model", from, &[models])?;
        }
        Ok(selection)
    }

    /// Leaves only these sessions. They must be ones that pass.
    pub fn narrow(&mut self, connection: &Connection, sessions: &[i64]) -> Result<(), QueryError> {
        connection.execute(
            "CREATE OR REPLACE TEMP TABLE chosen_session AS SELECT unnest(?::BIGINT[]) AS id",
            [id_list(sessions.iter().copied().map(Some))],
        )?;
        self.has_sessions = true;
        Ok(())
    }

    pub fn has_models(&self) -> bool {
        self.has_models
    }

    /// Whether any condition is about messages, and not only about their sessions.
    pub fn is_of_messages(&self) -> bool {
        self.has_sources || self.has_locations || self.has_models
    }

    /// Whether work that belongs to no message passes. Its source, location and model aren't known.
    pub fn has_work_without_message(&self, connection: &Connection) -> Result<bool, QueryError> {
        if self.has_sources || self.has_models {
            return Ok(false);
        }
        if !self.has_locations {
            return Ok(true);
        }
        let query = "SELECT count(*) > 0 FROM chosen_location WHERE id = 0";
        Ok(connection.query_row(query, [], |row| row.get(0))?)
    }

    pub fn of_sessions(&self) -> &'static str {
        if self.has_sessions {
            " AND session_id IN (SELECT id FROM chosen_session)"
        } else {
            ""
        }
    }

    pub fn of_facts(&self) -> String {
        self.of_sessions().to_owned() + &self.of_places()
    }

    fn of_places(&self) -> String {
        [
            (self.has_sources, " AND source_id IN (SELECT id FROM chosen_source)"),
            (
                self.has_locations,
                " AND coalesce(location_id, 0) IN (SELECT id FROM chosen_location)",
            ),
        ]
        .iter()
        .filter_map(|&(is_needed, condition)| is_needed.then_some(condition))
        .collect()
    }

    /// An expression that tells whether a fact of a session that passes also passes by itself. `calls` is as for
    /// [`Self::of_messages`].
    pub fn passes(&self, calls: &str) -> String {
        format!("(true {} {})", self.of_places(), self.of_messages(calls))
    }

    pub fn of_models(&self) -> &'static str {
        if self.has_models {
            " AND coalesce(model_id, 0) IN (SELECT id FROM chosen_model)"
        } else {
            ""
        }
    }

    /// One of the message's calls must have been to a chosen model. `calls` is a table with every call that the messages
    /// in question made.
    pub fn of_messages(&self, calls: &str) -> String {
        if self.has_models {
            format!(
                " AND message_id IN (SELECT message_id FROM {calls} WHERE true {})",
                self.of_models()
            )
        } else {
            String::new()
        }
    }
}

struct Condition {
    text: String,
    values: Vec<Value>,
}

fn any_of<T>(chosen: &[T], condition: impl Fn(&T, &mut Vec<Value>) -> &'static str) -> Condition {
    let mut values = Vec::new();
    let conditions: Vec<_> = chosen.iter().map(|chosen| condition(chosen, &mut values)).collect();
    let text = if conditions.is_empty() {
        "true".to_owned()
    } else {
        conditions.join(" OR ")
    };
    Condition { text, values }
}

fn named(names: &[Option<String>], is_name: &'static str, is_missing: &'static str) -> Condition {
    any_of(names, |name, values| match name {
        Some(name) => {
            values.push(Value::Text(name.clone()));
            is_name
        }
        None => is_missing,
    })
}

fn create(connection: &Connection, table: &str, from: &str, conditions: &[Condition]) -> Result<(), QueryError> {
    let all: Vec<_> = conditions
        .iter()
        .map(|condition| format!("({})", condition.text))
        .collect();
    connection.execute(
        &format!("CREATE TEMP TABLE {table} AS {from} WHERE {}", all.join(" AND ")),
        params_from_iter(conditions.iter().flat_map(|condition| &condition.values)),
    )?;
    Ok(())
}
