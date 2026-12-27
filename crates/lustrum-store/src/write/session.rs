use std::cmp::{Ordering, Reverse};

use lustrum_model::{Project, Session};
use rusqlite::{Row, params};

use super::{Writer, integer, prefer, shared::newest, source::Item};
use crate::WriteError;

pub const SESSIONS_OF_ITEM: &str = "SELECT session_id FROM session_part WHERE source_item_id = ?1";

#[derive(Debug, Clone, PartialEq, Eq)]
struct Facts {
    first_event_at: Option<i64>,
    last_event_at: Option<i64>,
    project_id: Option<i64>,
    start_directory: Option<String>,
    entrypoint: Option<String>,
    title: Option<String>,
    client_version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    holds_main_thread: bool,
    reading: u32,
    last_position: i64,
    facts: Facts,
}

fn read_facts(row: &Row<'_>) -> rusqlite::Result<Facts> {
    Ok(Facts {
        first_event_at: row.get("first_event_at")?,
        last_event_at: row.get("last_event_at")?,
        project_id: row.get("project_id")?,
        start_directory: row.get("start_directory")?,
        entrypoint: row.get("entrypoint")?,
        title: row.get("title")?,
        client_version: row.get("client_version")?,
    })
}

impl Part {
    fn followed_by(self, read_now: Self, has_newer_parser: bool) -> Self {
        let is_same_reading = self.reading == read_now.reading;
        let (new, old) = (read_now.facts, self.facts);
        if !is_same_reading && !has_newer_parser {
            return Self {
                facts: Facts {
                    // It is looked up on disk, so it stays known after the directory has been deleted.
                    project_id: new.project_id.or(old.project_id),
                    ..new
                },
                ..read_now
            };
        }
        let is_later = is_same_reading && read_now.last_position > self.last_position;
        Self {
            holds_main_thread: self.holds_main_thread || read_now.holds_main_thread,
            reading: self.reading,
            last_position: if is_later {
                read_now.last_position
            } else {
                self.last_position
            },
            facts: Facts {
                first_event_at: newest(Ordering::Equal, old.first_event_at, new.first_event_at, Ord::min),
                last_event_at: old.last_event_at.max(new.last_event_at),
                project_id: prefer(is_later, new.project_id, old.project_id),
                start_directory: old.start_directory.or(new.start_directory),
                entrypoint: old.entrypoint.or(new.entrypoint),
                title: prefer(is_later, new.title, old.title),
                client_version: prefer(is_later, new.client_version, old.client_version),
            },
        }
    }
}

/// Each part comes with its last position. They must be in the order that settles ties: the newest parser of their items
/// first, then by the items' names.
fn combine(mut parts: Vec<(i64, Facts)>) -> Facts {
    // Two items can be copies of one file, and a title can follow the last event.
    parts.sort_by_key(|(last_position, part)| Reverse((part.last_event_at, *last_position)));
    let mut parts: Vec<_> = parts.into_iter().map(|(_, part)| part).collect();

    let first_event_at = parts.iter().filter_map(|part| part.first_event_at).min();
    let last_event_at = parts.iter().filter_map(|part| part.last_event_at).max();
    let title = parts.iter_mut().find_map(|part| part.title.take());
    let client_version = parts.iter_mut().find_map(|part| part.client_version.take());

    parts.sort_by_key(|part| (part.first_event_at.is_none(), part.first_event_at));
    Facts {
        first_event_at,
        last_event_at,
        project_id: parts.iter().find_map(|part| part.project_id),
        start_directory: parts.iter_mut().find_map(|part| part.start_directory.take()),
        entrypoint: parts.iter_mut().find_map(|part| part.entrypoint.take()),
        title,
        client_version,
    }
}

impl Writer<'_> {
    pub fn store_session(&mut self, item: &Item<'_>, session: &Session) -> Result<(), WriteError> {
        let session_id = self.session(item, &session.id)?;
        let project_id = match &session.project {
            Some(project) => Some(self.project(item, project)?),
            None => None,
        };
        let read_now = Part {
            holds_main_thread: session.holds_main_thread,
            reading: item.reading,
            last_position: integer(session.last_position)?,
            facts: Facts {
                first_event_at: session.first_event_at,
                last_event_at: session.last_event_at,
                project_id,
                start_directory: session.start_directory.clone(),
                entrypoint: session.entrypoint.clone(),
                title: session.title.clone(),
                client_version: session.client_version.clone(),
            },
        };
        let stored = self.find(
            "SELECT * FROM session_part WHERE session_id = ?1 AND source_item_id = ?2",
            [session_id, item.id],
            |row| {
                Ok(Part {
                    holds_main_thread: row.get("holds_main_thread")?,
                    reading: row.get("reading")?,
                    last_position: row.get("last_position")?,
                    facts: read_facts(row)?,
                })
            },
        )?;
        let part = match stored.clone() {
            Some(stored) => stored.followed_by(read_now, item.has_newer_parser),
            None => read_now,
        };
        if stored.as_ref() != Some(&part) {
            self.save_part(session_id, item.id, &part)?;
        }
        let guess = session.guessed_project.as_ref();
        if guess.is_some() || stored.as_ref() != Some(&part) {
            self.combine_session(item, session_id, guess)?;
        }
        Ok(())
    }

    /// The parser version of an item settles ties between parts, also in sessions that the newer parser doesn't mention.
    pub fn combine_sessions_of(&mut self, item: &Item<'_>) -> Result<(), WriteError> {
        let sessions = self.list(SESSIONS_OF_ITEM, [item.id], |row| row.get(0))?;
        sessions
            .into_iter()
            .try_for_each(|session_id| self.combine_session(item, session_id, None))
    }

    fn save_part(&self, session_id: i64, item_id: i64, part: &Part) -> Result<(), WriteError> {
        let facts = &part.facts;
        self.execute(
            "INSERT INTO session_part (session_id, source_item_id, holds_main_thread, reading, last_position,
                                       first_event_at, last_event_at, project_id, start_directory, entrypoint, title,
                                       client_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT (session_id, source_item_id) DO UPDATE SET
                 holds_main_thread = excluded.holds_main_thread,
                 reading = excluded.reading, last_position = excluded.last_position,
                 first_event_at = excluded.first_event_at, last_event_at = excluded.last_event_at,
                 project_id = excluded.project_id,
                 start_directory = excluded.start_directory, entrypoint = excluded.entrypoint,
                 title = excluded.title, client_version = excluded.client_version",
            params![
                session_id,
                item_id,
                part.holds_main_thread,
                part.reading,
                part.last_position,
                facts.first_event_at,
                facts.last_event_at,
                facts.project_id,
                facts.start_directory,
                facts.entrypoint,
                facts.title,
                facts.client_version
            ],
        )
    }

    fn combine_session(&mut self, item: &Item<'_>, session_id: i64, guess: Option<&Project>) -> Result<(), WriteError> {
        let parts = self.list(
            "SELECT session_part.* FROM session_part
             JOIN source_item ON source_item.id = source_item_id JOIN source ON source.id = source_id
             WHERE session_id = ?1 ORDER BY source_item.parser_version DESC, source.name, source_item.name",
            [session_id],
            |row| Ok((row.get("last_position")?, read_facts(row)?)),
        )?;
        let mut facts = combine(parts);
        let stored = self.find("SELECT * FROM session WHERE id = ?1", [session_id], read_facts)?;
        if facts.project_id.is_none() {
            // Parts hold no guesses, so a project that none of them knows is the first one.
            let first_guess = stored.as_ref().and_then(|stored| stored.project_id);
            facts.project_id = match (first_guess, guess) {
                (None, Some(project)) => Some(self.project(item, project)?),
                (first_guess, _) => first_guess,
            };
        }
        if stored.as_ref() == Some(&facts) {
            return Ok(());
        }
        self.execute(
            "UPDATE session SET change_number = ?2, first_event_at = ?3, last_event_at = ?4, project_id = ?5,
                                start_directory = ?6, entrypoint = ?7, title = ?8, client_version = ?9
             WHERE id = ?1",
            params![
                session_id,
                self.changes.next(),
                facts.first_event_at,
                facts.last_event_at,
                facts.project_id,
                facts.start_directory,
                facts.entrypoint,
                facts.title,
                facts.client_version
            ],
        )
    }
}
