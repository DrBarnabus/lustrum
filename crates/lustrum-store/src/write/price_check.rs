use lustrum_model::{PriceCheck, PriceCheckFailure, PriceCheckProblem, Timestamp};
use rusqlite::{Connection, OptionalExtension, params};

use super::Writer;
use crate::WriteError;

pub fn read(connection: &Connection) -> Result<PriceCheck, WriteError> {
    let check = connection
        .prepare_cached("SELECT checked_at, changed_at, failed_at, failure FROM price_check")?
        .query_row([], |row| {
            let failed: Option<(Timestamp, String)> = row.get::<_, Option<_>>(2)?.zip(row.get(3)?);
            Ok(PriceCheck {
                checked_at: row.get(0)?,
                changed_at: row.get(1)?,
                failure: failed.map(|(at, problem)| PriceCheckFailure {
                    at,
                    problem: PriceCheckProblem::from_name(&problem).unwrap_or(PriceCheckProblem::Other),
                }),
                skipped: Vec::new(),
            })
        })
        .optional()?;
    let mut statement = connection.prepare_cached("SELECT model_name FROM skipped_price ORDER BY model_name")?;
    let skipped = statement.query_map([], |row| row.get(0))?;
    Ok(PriceCheck {
        skipped: skipped.collect::<rusqlite::Result<_>>()?,
        ..check.unwrap_or_default()
    })
}

impl Writer<'_> {
    pub fn note_price_check(&self, skipped: &[String], has_changed: bool, now: Timestamp) -> Result<(), WriteError> {
        self.execute(
            "INSERT INTO price_check (id, checked_at, changed_at) VALUES (1, ?1, ?2)
             ON CONFLICT DO UPDATE SET
                 checked_at = excluded.checked_at, changed_at = coalesce(excluded.changed_at, changed_at),
                 failed_at = NULL, failure = NULL",
            params![now, has_changed.then_some(now)],
        )?;
        self.execute("DELETE FROM skipped_price", [])?;
        skipped.iter().try_for_each(|model| {
            self.execute(
                "INSERT INTO skipped_price (model_name) VALUES (?1) ON CONFLICT DO NOTHING",
                [model],
            )
        })
    }

    pub fn note_failed_price_check(&self, failure: PriceCheckFailure) -> Result<(), WriteError> {
        self.execute(
            "INSERT INTO price_check (id, failed_at, failure) VALUES (1, ?1, ?2)
             ON CONFLICT DO UPDATE SET failed_at = excluded.failed_at, failure = excluded.failure",
            params![failure.at, failure.problem.name()],
        )
    }
}
