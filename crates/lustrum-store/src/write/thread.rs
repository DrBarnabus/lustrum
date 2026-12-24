use lustrum_model::Thread;
use rusqlite::{Row, params};

use super::{Writer, lookup::external_id, source::Item};
use crate::WriteError;

/// With the parser version it came from, so that the greatest is the newest known one.
type Versioned<T> = Option<(u32, T)>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Described {
    subagent_type: Versioned<String>,
    model: Versioned<String>,
    effort: Versioned<String>,
    depth: Versioned<u32>,
    parent: Versioned<String>,
    spawning_call: Versioned<String>,
}

fn value<T>(versioned: &Versioned<T>) -> Option<&T> {
    versioned.as_ref().map(|(_, value)| value)
}

fn version<T>(versioned: &Versioned<T>) -> Option<u32> {
    versioned.as_ref().map(|(version, _)| *version)
}

impl Described {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let version = |column: &str| row.get::<_, Option<u32>>(column);
        Ok(Self {
            subagent_type: version("subagent_type_parser_version")?.zip(row.get("subagent_type")?),
            model: version("model_parser_version")?.zip(row.get("model")?),
            effort: version("effort_parser_version")?.zip(row.get("effort")?),
            depth: version("depth_parser_version")?.zip(row.get("depth")?),
            parent: version("parent_parser_version")?.zip(row.get("parent")?),
            spawning_call: version("spawning_parser_version")?.zip(row.get("spawning_call")?),
        })
    }

    fn combined_with(self, other: Self) -> Self {
        Self {
            subagent_type: self.subagent_type.max(other.subagent_type),
            model: self.model.max(other.model),
            effort: self.effort.max(other.effort),
            depth: self.depth.max(other.depth),
            parent: self.parent.max(other.parent),
            spawning_call: self.spawning_call.max(other.spawning_call),
        }
    }

    fn has_same_values(&self, other: &Self) -> bool {
        value(&self.subagent_type) == value(&other.subagent_type)
            && value(&self.model) == value(&other.model)
            && value(&self.effort) == value(&other.effort)
            && value(&self.depth) == value(&other.depth)
            && value(&self.parent) == value(&other.parent)
            && value(&self.spawning_call) == value(&other.spawning_call)
    }
}

impl Writer<'_> {
    pub fn store_thread(&mut self, item: &Item<'_>, thread: &Thread) -> Result<(), WriteError> {
        let session_id = self.session(item, &thread.key.session)?;
        let thread_id = self.thread_in(session_id, external_id(&thread.key.thread)?)?;
        let parent = thread.parent.as_ref().map(external_id).transpose()?;
        // Everything named is looked up even if it loses, so the same rows exist whichever item arrives first.
        self.thread_references(
            session_id,
            thread.model.as_deref(),
            parent,
            thread.spawning_tool_call.as_deref(),
        )?;

        let from_this = |value: Option<&str>| value.map(|value| (item.parser_version, value.to_owned()));
        let read_now = Described {
            subagent_type: from_this(thread.subagent_type.as_deref()),
            model: from_this(thread.model.as_deref()),
            effort: from_this(thread.effort.as_deref()),
            depth: thread.depth.map(|depth| (item.parser_version, depth)),
            parent: from_this(parent),
            spawning_call: from_this(thread.spawning_tool_call.as_deref()),
        };
        let (change_number, stored) = self.connection.prepare_cached(
            "SELECT thread.*, model.name AS model, parent.external_id AS parent, tool_call.external_id AS spawning_call
             FROM thread LEFT JOIN model ON model.id = thread.model_id
             LEFT JOIN thread AS parent ON parent.id = thread.parent_thread_id
             LEFT JOIN tool_call ON tool_call.id = thread.spawning_tool_call_id
             WHERE thread.id = ?1",
        )?
        .query_row([thread_id], |row| Ok((row.get("change_number")?, Described::read(row)?)))?;
        let described = stored.clone().combined_with(read_now);
        if described == stored {
            return Ok(());
        }
        let change_number = self.changes.next_if(!described.has_same_values(&stored), change_number);
        let [model_id, parent_thread_id, spawning_tool_call_id] = self.thread_references(
            session_id,
            value(&described.model).map(String::as_str),
            value(&described.parent).map(String::as_str),
            value(&described.spawning_call).map(String::as_str),
        )?;
        self.execute(
            "UPDATE thread SET change_number = ?2, subagent_type = ?3, model_id = ?4, effort = ?5, depth = ?6,
                               parent_thread_id = ?7, spawning_tool_call_id = ?8, subagent_type_parser_version = ?9,
                               model_parser_version = ?10, effort_parser_version = ?11, depth_parser_version = ?12,
                               parent_parser_version = ?13, spawning_parser_version = ?14
             WHERE id = ?1",
            params![
                thread_id,
                change_number,
                value(&described.subagent_type),
                model_id,
                value(&described.effort),
                value(&described.depth),
                parent_thread_id,
                spawning_tool_call_id,
                version(&described.subagent_type),
                version(&described.model),
                version(&described.effort),
                version(&described.depth),
                version(&described.parent),
                version(&described.spawning_call)
            ],
        )
    }

    fn thread_references(
        &mut self,
        session_id: i64,
        model: Option<&str>,
        parent: Option<&str>,
        spawning_call: Option<&str>,
    ) -> Result<[Option<i64>; 3], WriteError> {
        Ok([
            model.map(|model| self.model(model)).transpose()?,
            parent.map(|parent| self.thread_in(session_id, parent)).transpose()?,
            spawning_call.map(|call| self.tool_call(call)).transpose()?,
        ])
    }
}
