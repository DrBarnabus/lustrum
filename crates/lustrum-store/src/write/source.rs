use lustrum_model::{Batch, Source, SourceItem};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::Writer;
use crate::WriteError;

pub struct Item<'a> {
    pub id: i64,
    pub source: &'a str,
    pub name: &'a str,
    pub agent_type: String,
    pub reading: u32,
    pub parser_version: u32,
    pub has_newer_parser: bool,
    pub was_expired: bool,
    /// Whether an older parser had read it until now.
    pub is_upgraded: bool,
}

const FIND: &str = "
    SELECT source_item.id, source_item.change_number, source_item.name, checkpoint, reading, parser_version, expired
    FROM source_item JOIN source ON source.id = source_id
    WHERE source.name = ?1 AND source_item.name = ?2";

const LIST: &str = "
    SELECT source_item.id, source_item.change_number, source_item.name, checkpoint, reading, parser_version, expired
    FROM source_item JOIN source ON source.id = source_id
    WHERE source.name = ?1 ORDER BY source_item.name";

pub fn find_path(connection: &Connection, source: &str) -> Result<Option<String>, WriteError> {
    let found = connection
        .prepare_cached("SELECT path FROM source WHERE name = ?1")?
        .query_row([source], |row| row.get(0));
    Ok(found.optional()?)
}

pub fn find(connection: &Connection, source: &str, item: &str) -> Result<Option<SourceItem>, WriteError> {
    let found = connection
        .prepare_cached(FIND)?
        .query_row([source, item], read)
        .optional()?;
    Ok(found.map(|(_, _, item)| item))
}

pub fn find_id(connection: &Connection, source: &str, item: &str) -> Result<Option<i64>, WriteError> {
    let found = connection
        .prepare_cached(FIND)?
        .query_row([source, item], |row| row.get(0));
    Ok(found.optional()?)
}

pub fn list(connection: &Connection, source: &str) -> Result<Vec<SourceItem>, WriteError> {
    let mut statement = connection.prepare_cached(LIST)?;
    let items = statement.query_map([source], |row| read(row).map(|(_, _, item)| item))?;
    Ok(items.collect::<rusqlite::Result<_>>()?)
}

fn read(row: &Row<'_>) -> rusqlite::Result<(i64, i64, SourceItem)> {
    let item = SourceItem {
        name: row.get(2)?,
        checkpoint: row.get::<_, Option<_>>(3)?.unwrap_or_default(),
        reading: row.get(4)?,
        parser_version: row.get(5)?,
        expired: row.get(6)?,
    };
    Ok((row.get(0)?, row.get(1)?, item))
}

impl Writer<'_> {
    pub fn register_source(&mut self, source: &Source) -> Result<(), WriteError> {
        let (mode, state) = (source.mode.name(), source.state.name());
        let is_stored = self.find(
            "SELECT 1 FROM source WHERE (name, path, agent_type, mode, state) = (?1, ?2, ?3, ?4, ?5)",
            params![source.name, source.path, source.agent_type, mode, state],
            |_| Ok(()),
        )?;
        if is_stored.is_some() {
            return Ok(());
        }
        self.execute(
            "INSERT INTO source (change_number, name, path, agent_type, mode, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (name) DO UPDATE SET
                 change_number = excluded.change_number, path = excluded.path, agent_type = excluded.agent_type,
                 mode = excluded.mode, state = excluded.state",
            params![
                self.changes.next(),
                source.name,
                source.path,
                source.agent_type,
                mode,
                state
            ],
        )
    }

    pub fn store_item<'a>(&mut self, batch: &'a Batch) -> Result<Item<'a>, WriteError> {
        let (source_id, agent_type) = self
            .find(
                "SELECT id, agent_type FROM source WHERE name = ?1",
                [&batch.source],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .ok_or(WriteError::UnknownSource)?;
        let stored = self.find(FIND, [&batch.source, &batch.item], read)?;
        let newest_parser = stored.as_ref().map_or(0, |(_, _, stored)| stored.parser_version);
        let was_expired = stored.as_ref().is_some_and(|(_, _, stored)| stored.expired);
        let is_upgraded = stored.is_some() && newest_parser < batch.parser_version;
        let read_now = SourceItem {
            name: batch.item.clone(),
            checkpoint: batch.checkpoint.clone(),
            reading: batch.reading,
            parser_version: batch.parser_version.max(newest_parser),
            expired: false,
        };
        let id = match stored {
            Some((id, change_number, stored)) => {
                if stored != read_now {
                    let changed = stored.expired || stored.parser_version != read_now.parser_version;
                    self.save_item(source_id, self.changes.next_if(changed, change_number), &read_now)?;
                }
                if stored.reading < read_now.reading {
                    self.execute("DELETE FROM skipped WHERE source_item_id = ?1", [id])?;
                }
                id
            }
            None => {
                self.save_item(source_id, self.changes.next(), &read_now)?;
                self.connection.last_insert_rowid()
            }
        };
        Ok(Item {
            id,
            source: &batch.source,
            name: &batch.item,
            agent_type,
            reading: batch.reading,
            parser_version: batch.parser_version,
            has_newer_parser: newest_parser > batch.parser_version,
            was_expired,
            is_upgraded,
        })
    }

    pub fn mark_expired(&mut self, source: &str, item: &str) -> Result<(), WriteError> {
        let (id, _, stored) = self
            .find(FIND, [source, item], read)?
            .ok_or(WriteError::UnknownSourceItem)?;
        if stored.expired {
            return Ok(());
        }
        self.expire(id)
    }

    pub fn expire_other_sources(&mut self, followed: &[&str]) -> Result<(), WriteError> {
        let present = self.list(
            "SELECT source_item.id, source.name FROM source_item JOIN source ON source.id = source_id
             WHERE NOT expired ORDER BY source_item.id",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let others = present
            .into_iter()
            .filter(|(_, source): &(i64, String)| !followed.contains(&source.as_str()));
        others.map(|(id, _)| id).try_for_each(|id| self.expire(id))
    }

    fn expire(&self, id: i64) -> Result<(), WriteError> {
        self.execute(
            "UPDATE source_item SET expired = 1, change_number = ?2 WHERE id = ?1",
            [id, self.changes.next()],
        )
    }

    fn save_item(&self, source_id: i64, change_number: i64, item: &SourceItem) -> Result<(), WriteError> {
        self.execute(
            "INSERT INTO source_item (change_number, source_id, name, checkpoint, reading, parser_version, expired)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (source_id, name) DO UPDATE SET
                 change_number = excluded.change_number, checkpoint = excluded.checkpoint,
                 reading = excluded.reading,
                 parser_version = excluded.parser_version, expired = excluded.expired",
            params![
                change_number,
                source_id,
                item.name,
                item.checkpoint,
                item.reading,
                item.parser_version,
                item.expired
            ],
        )
    }
}
