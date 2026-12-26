use std::{
    cell::Cell,
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension};

use crate::{LastChange, WriteError};

const KEY: &str = "change_number";

pub struct Changes {
    saved: i64,
    latest: Cell<i64>,
}

impl Changes {
    pub fn load(connection: &Connection) -> Result<Self, WriteError> {
        let saved = connection
            .prepare_cached("SELECT value FROM meta WHERE key = ?1")?
            .query_row([KEY], |row| row.get(0))
            .optional()?
            .unwrap_or(0);
        Ok(Self {
            saved,
            latest: Cell::new(saved),
        })
    }

    pub fn next(&self) -> i64 {
        self.latest.set(self.latest.get() + 1);
        self.latest.get()
    }

    pub fn next_if(&self, changed: bool, current: i64) -> i64 {
        if changed { self.next() } else { current }
    }

    pub fn any(&self) -> bool {
        self.latest.get() != self.saved
    }

    /// The first changes that are saved since the database was opened start a new run.
    pub fn save(&self, connection: &Connection, has_write_run: bool) -> Result<(), WriteError> {
        if self.any() {
            let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            let now = i64::try_from(now.as_millis()).map_err(|_| WriteError::NumberTooLarge)?;
            if has_write_run {
                connection
                    .prepare_cached("UPDATE write_run SET changed_at = ?1 WHERE id = (SELECT max(id) FROM write_run)")?
                    .execute([now])?;
            } else {
                connection
                    .prepare_cached("INSERT INTO write_run (previous_change_number, changed_at) VALUES (?1, ?2)")?
                    .execute([self.saved, now])?;
            }
            connection
                .prepare_cached(
                    "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT DO UPDATE SET value = excluded.value",
                )?
                .execute((KEY, self.latest.get()))?;
        }
        Ok(())
    }
}

pub fn last(connection: &Connection) -> Result<Option<LastChange>, WriteError> {
    Ok(connection
        .prepare_cached(
            "SELECT meta.value, write_run.changed_at FROM meta, write_run
             WHERE meta.key = ?1 AND write_run.id = (SELECT max(id) FROM write_run)",
        )?
        .query_row([KEY], |row| {
            Ok(LastChange {
                number: row.get(0)?,
                stored_at: row.get(1)?,
            })
        })
        .optional()?)
}
