use lustrum_model::{Location, Project, ThreadId, ThreadKey, Tool};
use rusqlite::{Params, Row, params};

use super::{
    Writer,
    cache::Key,
    shared::{Shared, newest, newest_of},
    source::Item,
};
use crate::WriteError;

fn first_column(row: &Row<'_>) -> rusqlite::Result<i64> {
    row.get(0)
}

pub fn external_id(thread: &ThreadId) -> Result<&str, WriteError> {
    match thread {
        ThreadId::Main => Ok(""),
        ThreadId::Subagent(id) if id.is_empty() => Err(WriteError::MissingThreadId),
        ThreadId::Subagent(id) => Ok(id),
    }
}

/// Older than any parser, so that whatever a parser finds replaces a guess.
const GUESS: u32 = 0;

impl Writer<'_> {
    pub fn model(&mut self, name: &str) -> Result<i64, WriteError> {
        self.cached(Key::Model(name.to_owned()), |writer| {
            writer.find_or_insert(
                "SELECT id FROM model WHERE name = ?1",
                "INSERT INTO model (name, change_number) VALUES (?1, ?2)",
                name,
            )
        })
    }

    pub fn descriptor(&mut self, value: &str) -> Result<i64, WriteError> {
        self.cached(Key::Descriptor(value.to_owned()), |writer| {
            writer.find_or_insert(
                "SELECT id FROM descriptor WHERE value = ?1",
                "INSERT INTO descriptor (value, change_number) VALUES (?1, ?2)",
                value,
            )
        })
    }

    pub fn tool_call(&self, id: &str) -> Result<i64, WriteError> {
        self.find_or_insert(
            "SELECT id FROM tool_call WHERE external_id = ?1",
            "INSERT INTO tool_call (external_id, change_number) VALUES (?1, ?2)",
            id,
        )
    }

    pub fn session(&mut self, item: &Item<'_>, id: &str) -> Result<i64, WriteError> {
        let key = Key::Session {
            agent_type: item.agent_type.clone(),
            id: id.to_owned(),
        };
        self.cached(key, |writer| {
            let found = writer.find(
                "SELECT id FROM session WHERE agent_type = ?1 AND external_id = ?2",
                [&item.agent_type, id],
                first_column,
            )?;
            match found {
                Some(id) => Ok(id),
                None => writer.insert(
                    "INSERT INTO session (agent_type, external_id, change_number) VALUES (?1, ?2, ?3)",
                    params![item.agent_type, id, writer.changes.next()],
                ),
            }
        })
    }

    pub fn thread(&mut self, item: &Item<'_>, key: &ThreadKey) -> Result<i64, WriteError> {
        let session_id = self.session(item, &key.session)?;
        self.thread_in(session_id, external_id(&key.thread)?)
    }

    pub fn thread_in(&mut self, session_id: i64, id: &str) -> Result<i64, WriteError> {
        let key = Key::Thread {
            session_id,
            id: id.to_owned(),
        };
        self.cached(key, |writer| {
            writer.find_or_insert_in(
                "SELECT id FROM thread WHERE session_id = ?1 AND external_id = ?2",
                "INSERT INTO thread (session_id, external_id, change_number) VALUES (?1, ?2, ?3)",
                session_id,
                id,
            )
        })
    }

    pub fn turn(&mut self, thread_id: i64, id: &str) -> Result<i64, WriteError> {
        let key = Key::Turn {
            thread_id,
            id: id.to_owned(),
        };
        self.cached(key, |writer| {
            writer.find_or_insert_in(
                "SELECT id FROM turn WHERE thread_id = ?1 AND external_id = ?2",
                "INSERT INTO turn (thread_id, external_id, change_number) VALUES (?1, ?2, ?3)",
                thread_id,
                id,
            )
        })
    }

    pub fn tool(&mut self, item: &Item<'_>, tool: &Tool) -> Result<i64, WriteError> {
        self.cached(Key::Tool(item.parser_version, tool.clone()), |writer| {
            let found = writer.find("SELECT * FROM tool WHERE name = ?1", [&tool.name], |row| {
                let facts: (String, Option<String>) = (row.get("kind")?, row.get("mcp_server")?);
                Ok((row.get("id")?, Shared::read(row, facts)?))
            })?;
            let (id, stored): (Option<i64>, _) = found.unzip();
            let read_now = (tool.kind.name().to_owned(), tool.mcp_server.clone());
            let Some(row) = writer.share(stored, item.parser_version, read_now, |age, stored, new| {
                (
                    newest_of(age, stored.0, new.0, Ord::max),
                    newest(age, stored.1, new.1, Ord::max),
                )
            }) else {
                return id.ok_or(WriteError::UnexpectedValue);
            };
            writer.upsert(
                "INSERT INTO tool (change_number, name, kind, mcp_server, parser_version) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (name) DO UPDATE SET
                     change_number = excluded.change_number, kind = excluded.kind, mcp_server = excluded.mcp_server,
                     parser_version = excluded.parser_version
                 RETURNING id",
                params![
                    row.change_number,
                    tool.name,
                    row.facts.0,
                    row.facts.1,
                    row.parser_version
                ],
            )
        })
    }

    pub fn location(&mut self, item: &Item<'_>, location: &Location) -> Result<i64, WriteError> {
        self.cached(Key::Location(item.parser_version, location.clone()), |writer| {
            let host = location.host.as_deref().unwrap_or_default();
            let branch = location.branch.as_deref().unwrap_or_default();
            let (worktree, parser_version) = match &location.worktree {
                Some(worktree) => (Some(worktree), item.parser_version),
                None => (location.guessed_worktree.as_ref(), GUESS),
            };
            let found: Option<(i64, i64, u32, Option<String>)> = writer.find(
                "SELECT id, change_number, parser_version, worktree FROM location
                 WHERE directory = ?1 AND branch = ?2 AND host = ?3",
                [&location.directory, branch, host],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            let change_number = match found {
                None => writer.changes.next(),
                Some((id, change_number, version, stored)) => {
                    // A worktree that was known stays known after it has been deleted from the disk.
                    let is_better = match &stored {
                        Some(stored) => {
                            location.worktree.is_some() && (parser_version, worktree) > (version, Some(stored))
                        }
                        None => worktree.is_some(),
                    };
                    if !is_better {
                        return Ok(id);
                    }
                    writer.changes.next_if(stored.as_ref() != worktree, change_number)
                }
            };
            writer.upsert(
                "INSERT INTO location (change_number, host, directory, branch, worktree, parser_version)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (directory, branch, host) DO UPDATE SET
                     change_number = excluded.change_number, worktree = excluded.worktree,
                     parser_version = excluded.parser_version
                 RETURNING id",
                params![
                    change_number,
                    host,
                    location.directory,
                    branch,
                    worktree,
                    parser_version
                ],
            )
        })
    }

    pub fn project(&mut self, item: &Item<'_>, project: &Project) -> Result<i64, WriteError> {
        self.cached(Key::Project(item.parser_version, project.clone()), |writer| {
            let host = project.host.as_deref().unwrap_or_default();
            let found: Option<(i64, i64, u32, String)> = writer.find(
                "SELECT id, change_number, parser_version, display_name FROM project
                 WHERE root_path = ?1 AND host = ?2",
                [&project.root_path, host],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            let change_number = match found {
                None => writer.changes.next(),
                Some((id, change_number, version, stored)) => {
                    if (item.parser_version, &project.display_name) <= (version, &stored) {
                        return Ok(id);
                    }
                    writer.changes.next_if(stored != project.display_name, change_number)
                }
            };
            writer.upsert(
                "INSERT INTO project (change_number, root_path, host, display_name, parser_version)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (root_path, host) DO UPDATE SET
                     change_number = excluded.change_number, display_name = excluded.display_name,
                     parser_version = excluded.parser_version
                 RETURNING id",
                params![
                    change_number,
                    project.root_path,
                    host,
                    project.display_name,
                    item.parser_version
                ],
            )
        })
    }

    fn cached(
        &mut self,
        key: Key,
        look_up: impl FnOnce(&mut Self) -> Result<i64, WriteError>,
    ) -> Result<i64, WriteError> {
        if let Some(id) = self.caches.id(&key) {
            return Ok(id);
        }
        let id = look_up(self)?;
        self.caches.remember(key, id);
        Ok(id)
    }

    fn find_or_insert(&self, find: &str, insert: &str, value: &str) -> Result<i64, WriteError> {
        match self.find(find, [value], first_column)? {
            Some(id) => Ok(id),
            None => self.insert(insert, params![value, self.changes.next()]),
        }
    }

    fn find_or_insert_in(&self, find: &str, insert: &str, owner: i64, value: &str) -> Result<i64, WriteError> {
        match self.find(find, params![owner, value], first_column)? {
            Some(id) => Ok(id),
            None => self.insert(insert, params![owner, value, self.changes.next()]),
        }
    }

    fn upsert(&self, sql: &str, params: impl Params) -> Result<i64, WriteError> {
        Ok(self.connection.prepare_cached(sql)?.query_row(params, first_column)?)
    }
}
