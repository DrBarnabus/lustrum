use std::{
    cell::Cell,
    time::{SystemTime, UNIX_EPOCH},
};

use lustrum_model::Timestamp;
use rusqlite::{Connection, OptionalExtension};

use crate::{LastChange, WriteError};

const KEY: &str = "change_number";
/// How far many commits in a short time can have got ahead of the clock. If it is further back, it was set back.
const LONGEST_LEAD_MS: Timestamp = 1_000;

pub struct Changes {
    saved: i64,
    saved_at: Option<Timestamp>,
    latest: Cell<i64>,
}

impl Changes {
    pub fn load(connection: &Connection) -> Result<Self, WriteError> {
        let last = last(connection)?;
        let saved = last.map_or(0, |last| last.number);
        Ok(Self {
            saved,
            saved_at: last.map(|last| last.stored_at),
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
    pub fn save(
        &self,
        connection: &Connection,
        has_write_run: bool,
        clock: impl FnOnce() -> Result<Timestamp, WriteError>,
    ) -> Result<(), WriteError> {
        if self.any() {
            let now = time_after(self.saved_at, clock()?);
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

pub fn read_clock() -> Result<Timestamp, WriteError> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(now.as_millis()).map_err(|_| WriteError::NumberTooLarge)
}

/// Never the time of the commit before, by which clients tell whether they have the latest data.
fn time_after(last: Option<Timestamp>, clock: Timestamp) -> Timestamp {
    match last {
        Some(last) if (0..=LONGEST_LEAD_MS).contains(&last.saturating_sub(clock)) => last + 1,
        _ => clock,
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
