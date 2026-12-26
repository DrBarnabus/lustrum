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
    start: Start,
}

/// The parent and the call that started the thread. Those that were described together stay together, and count before
/// any that was described alone.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Start {
    Together(Pair),
    Apart {
        parent: Versioned<String>,
        call: Versioned<String>,
    },
}

/// The greatest counts, so the order of the fields matters.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Pair {
    parser_version: u32,
    call: String,
    parent: String,
}

fn value<T>(versioned: &Versioned<T>) -> Option<&T> {
    versioned.as_ref().map(|(_, value)| value)
}

fn version<T>(versioned: &Versioned<T>) -> Option<u32> {
    versioned.as_ref().map(|(version, _)| *version)
}

impl Start {
    fn new(parser_version: u32, parent: Option<&str>, call: Option<&str>) -> Self {
        match (parent, call) {
            (Some(parent), Some(call)) => Self::Together(Pair {
                parser_version,
                call: call.to_owned(),
                parent: parent.to_owned(),
            }),
            _ => Self::Apart {
                parent: parent.map(|parent| (parser_version, parent.to_owned())),
                call: call.map(|call| (parser_version, call.to_owned())),
            },
        }
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let parent: Option<String> = row.get("parent")?;
        let parent_version: Option<u32> = row.get("parent_parser_version")?;
        let call = row
            .get::<_, Option<u32>>("spawning_parser_version")?
            .zip(row.get("spawning_call")?);
        Ok(match (parent, parent_version, call) {
            (Some(parent), None, Some((parser_version, call))) => Self::Together(Pair {
                parser_version,
                call,
                parent,
            }),
            (parent, parent_version, call) => Self::Apart {
                parent: parent_version.zip(parent),
                call,
            },
        })
    }

    fn combined_with(self, other: Self) -> Self {
        match (self, other) {
            (Self::Together(one), Self::Together(other)) => Self::Together(one.max(other)),
            (Self::Together(pair), Self::Apart { .. }) | (Self::Apart { .. }, Self::Together(pair)) => {
                Self::Together(pair)
            }
            (
                Self::Apart { parent, call },
                Self::Apart {
                    parent: other_parent,
                    call: other_call,
                },
            ) => Self::Apart {
                parent: parent.max(other_parent),
                call: call.max(other_call),
            },
        }
    }

    fn parent(&self) -> Option<&str> {
        match self {
            Self::Together(pair) => Some(&pair.parent),
            Self::Apart { parent, .. } => value(parent).map(String::as_str),
        }
    }

    fn call(&self) -> Option<&str> {
        match self {
            Self::Together(pair) => Some(&pair.call),
            Self::Apart { call, .. } => value(call).map(String::as_str),
        }
    }

    fn parent_version(&self) -> Option<u32> {
        match self {
            Self::Together(_) => None,
            Self::Apart { parent, .. } => version(parent),
        }
    }

    fn call_version(&self) -> Option<u32> {
        match self {
            Self::Together(pair) => Some(pair.parser_version),
            Self::Apart { call, .. } => version(call),
        }
    }
}

impl Described {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let version = |column: &str| row.get::<_, Option<u32>>(column);
        Ok(Self {
            subagent_type: version("subagent_type_parser_version")?.zip(row.get("subagent_type")?),
            model: version("model_parser_version")?.zip(row.get("model")?),
            effort: version("effort_parser_version")?.zip(row.get("effort")?),
            depth: version("depth_parser_version")?.zip(row.get("depth")?),
            start: Start::read(row)?,
        })
    }

    fn combined_with(self, other: Self) -> Self {
        Self {
            subagent_type: self.subagent_type.max(other.subagent_type),
            model: self.model.max(other.model),
            effort: self.effort.max(other.effort),
            depth: self.depth.max(other.depth),
            start: self.start.combined_with(other.start),
        }
    }

    fn has_same_values(&self, other: &Self) -> bool {
        value(&self.subagent_type) == value(&other.subagent_type)
            && value(&self.model) == value(&other.model)
            && value(&self.effort) == value(&other.effort)
            && value(&self.depth) == value(&other.depth)
            && self.start.parent() == other.start.parent()
            && self.start.call() == other.start.call()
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
            start: Start::new(item.parser_version, parent, thread.spawning_tool_call.as_deref()),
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
            described.start.parent(),
            described.start.call(),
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
                described.start.parent_version(),
                described.start.call_version()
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
