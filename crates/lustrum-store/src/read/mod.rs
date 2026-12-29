pub mod comparison;
mod filter_options;
mod price;
mod project;
pub mod rows;
mod session;
#[cfg(test)]
mod tests;

use lustrum_model::Timestamp;
use rusqlite::{OptionalExtension, Params, Transaction};

use crate::{ReadError, ReadOnlyStore, schema};
use rows::{FromRow, StoredRow};
pub use session::{MOST_LISTED_CALLS, MissedCaches, SessionNames};

/// How far a reader has got in one database's changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Which opening of the database wrote the change, or `None` if nothing has ever been written.
    pub write_run: Option<i64>,
    pub change_number: i64,
}

/// The database at one moment, whatever is committed meanwhile. Unmerged writes pile up while one is held.
#[derive(Debug)]
pub struct Snapshot<'a> {
    transaction: Transaction<'a>,
    position: Position,
    changed_at: Option<Timestamp>,
    schema_version: u32,
}

impl ReadOnlyStore {
    pub fn snapshot(&mut self) -> Result<Snapshot<'_>, ReadError> {
        let transaction = self.connection.transaction()?;
        let schema_version = schema::version(&transaction)?;
        schema::refuse_unsupported(schema_version)?;
        let (position, changed_at) = transaction
            .prepare_cached(
                "SELECT (SELECT random_id FROM write_run ORDER BY id DESC LIMIT 1),
                        coalesce((SELECT value FROM meta WHERE key = 'change_number'), 0),
                        (SELECT changed_at FROM write_run ORDER BY id DESC LIMIT 1)",
            )?
            .query_row([], |row| {
                let position = Position {
                    write_run: row.get(0)?,
                    change_number: row.get(1)?,
                };
                Ok((position, row.get(2)?))
            })?;
        Ok(Snapshot {
            position,
            changed_at,
            schema_version,
            transaction,
        })
    }
}

impl Snapshot<'_> {
    pub fn position(&self) -> Position {
        self.position
    }

    /// When the latest change was stored, or `None` if nothing ever was.
    pub fn changed_at(&self) -> Option<Timestamp> {
        self.changed_at
    }

    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    /// Whether everything up to that position is part of this database's own history. It isn't in another database,
    /// or in one restored from a backup made before that position, even if it has been written to since.
    pub fn includes(&self, position: Position) -> Result<bool, ReadError> {
        let Some(write_run) = position.write_run else {
            return Ok(position.change_number == 0);
        };
        let last_of_run: Option<i64> = self
            .transaction
            .prepare_cached(
                "SELECT coalesce(
                     (SELECT previous_change_number FROM write_run AS next WHERE next.id > run.id ORDER BY id LIMIT 1),
                     ?2)
                 FROM write_run AS run WHERE random_id = ?1",
            )?
            .query_row([write_run, self.position.change_number], |row| row.get(0))
            .optional()?;
        Ok(last_of_run.is_some_and(|last| position.change_number <= last))
    }

    /// Visits every row, in the order of its key.
    pub fn all<T: StoredRow, E: From<ReadError>>(&self, visit: impl FnMut(T) -> Result<(), E>) -> Result<(), E> {
        self.visit(&all_query::<T>(), [], visit)
    }

    /// Visits each row once if anything in it changed after that change number.
    pub fn changed<T: StoredRow, E: From<ReadError>>(
        &self,
        after: i64,
        visit: impl FnMut(T) -> Result<(), E>,
    ) -> Result<(), E> {
        self.visit(&changed_query::<T>(), [after], visit)
    }

    /// How many rows `all` would visit, leaving out tool calls without a message. `None` if finding out would mean
    /// reading a table that grows with every message.
    pub fn count<T: StoredRow>(&self) -> Result<Option<i64>, ReadError> {
        let Some(query) = T::COUNT else {
            return Ok(None);
        };
        let count: Option<i64> = self
            .transaction
            .prepare_cached(query)?
            .query_row([], |row| row.get(0))?;
        Ok(Some(count.unwrap_or(0)))
    }

    fn visit<T: FromRow, E: From<ReadError>>(
        &self,
        query: &str,
        params: impl Params,
        mut visit: impl FnMut(T) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut statement = self.transaction.prepare_cached(query).map_err(ReadError::from)?;
        let mut rows = statement.query(params).map_err(ReadError::from)?;
        while let Some(row) = rows.next().map_err(ReadError::from)? {
            visit(T::read(row).map_err(ReadError::from)?)?;
        }
        Ok(())
    }
}

/// Every row starts with its key, after a filler column.
fn all_query<T: StoredRow>() -> String {
    let only = T::ONLY.map(|only| format!("WHERE {only} ")).unwrap_or_default();
    format!("{} {only}ORDER BY 2", T::SELECT)
}

fn changed_query<T: StoredRow>() -> String {
    let (select, table) = (T::SELECT, T::TABLE);
    let is_changed = |table: &str| format!("{table}.change_number > ?1");
    let own = is_changed(table);
    let only = T::ONLY.map(|only| format!(" AND {only}")).unwrap_or_default();
    match T::INCLUDES {
        None => format!("{select} WHERE {own}{only}"),
        Some(other) => format!(
            "{select} WHERE {own}{only} UNION ALL {select} WHERE {} AND NOT ({own}){only}",
            is_changed(other)
        ),
    }
}
