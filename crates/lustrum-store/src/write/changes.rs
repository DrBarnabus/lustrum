use std::cell::Cell;

use rusqlite::{Connection, OptionalExtension};

use crate::WriteError;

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

    pub fn start_write_run(&self, connection: &Connection) -> Result<(), WriteError> {
        connection
            .prepare_cached("INSERT INTO write_run (previous_change_number) VALUES (?1)")?
            .execute([self.saved])?;
        Ok(())
    }

    pub fn save(&self, connection: &Connection) -> Result<(), WriteError> {
        if self.any() {
            connection
                .prepare_cached(
                    "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT DO UPDATE SET value = excluded.value",
                )?
                .execute((KEY, self.latest.get()))?;
        }
        Ok(())
    }
}
