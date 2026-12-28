mod cache;
mod changes;
mod lookup;
mod message;
mod model_call;
pub(crate) mod price;
mod price_check;
mod record;
mod session;
mod shared;
mod skipped;
mod source;
#[cfg(test)]
mod tests;
mod thread;
mod tool_call;

use std::{collections::BTreeMap, mem};

use lustrum_model::{
    Batch, Price, PriceCheck, PriceCheckFailure, PriceOrigin, SkippedCount, Source, SourceItem, Timestamp,
};
use rusqlite::{Connection, OptionalExtension, Params, Row, TransactionBehavior};

pub use cache::Caches;

use crate::{Store, WriteError};
use changes::Changes;

/// The end of the latest commit that changed anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastChange {
    pub number: i64,
    pub stored_at: Timestamp,
}

impl Store {
    pub fn register_source(&mut self, source: &Source) -> Result<(), WriteError> {
        self.write(|writer| writer.register_source(source))
    }

    /// Takes these as every price of the origin, and withdraws those that are no longer among them. If two have the same
    /// model and start, the last one counts. Every stored call gets the cost that all prices together now give it.
    pub fn replace_prices(&mut self, origin: PriceOrigin, prices: &[Price]) -> Result<(), WriteError> {
        self.replace_prices_together(&[(origin, prices)])
    }

    /// As [`Self::replace_prices`] for several origins in a single commit, which prices every stored call only once.
    pub fn replace_prices_together(&mut self, lists: &[(PriceOrigin, &[Price])]) -> Result<(), WriteError> {
        self.write(|writer| writer.replace_prices(lists).map(drop))
    }

    /// As [`Self::replace_prices`] for downloaded ones, and notes in the same commit when that was and which models were
    /// `skipped`. Returns whether any price is different.
    pub fn update_downloaded_prices(
        &mut self,
        prices: &[Price],
        skipped: &[String],
        now: Timestamp,
    ) -> Result<bool, WriteError> {
        self.write(|writer| {
            let has_changed = writer.replace_prices(&[(PriceOrigin::Downloaded, prices)])?;
            writer.note_price_check(skipped, has_changed, now)?;
            Ok(has_changed)
        })
    }

    pub fn note_failed_price_check(&mut self, failure: PriceCheckFailure) -> Result<(), WriteError> {
        self.write(|writer| writer.note_failed_price_check(failure))
    }

    pub fn price_check(&self) -> Result<PriceCheck, WriteError> {
        price_check::read(&self.connection)
    }

    /// Every price of the origin that hasn't been withdrawn, by model and start.
    pub fn prices(&self, origin: PriceOrigin) -> Result<Vec<Price>, WriteError> {
        price::list(&self.connection, origin)
    }

    /// Stores everything in the batch together with its checkpoint, or nothing at all.
    pub fn apply(&mut self, batch: &Batch) -> Result<(), WriteError> {
        self.apply_all([batch])
    }

    /// Stores every batch together with its checkpoint in a single commit, or nothing at all.
    pub fn apply_all<'a>(&mut self, batches: impl IntoIterator<Item = &'a Batch>) -> Result<(), WriteError> {
        self.write(|writer| batches.into_iter().try_for_each(|batch| writer.apply(batch)))
    }

    /// Marks every item in a single commit, or none if any of them has never been stored.
    pub fn mark_expired(
        &mut self,
        source: &str,
        items: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<(), WriteError> {
        self.write(|writer| {
            items
                .into_iter()
                .try_for_each(|item| writer.mark_expired(source, item.as_ref()))
        })
    }

    /// Marks every item of every source that isn't among these in a single commit, because nobody looks for them any more.
    pub fn expire_other_sources(&mut self, followed: &[&str]) -> Result<(), WriteError> {
        self.write(|writer| writer.expire_other_sources(followed))
    }

    pub fn source_item(&self, source: &str, item: &str) -> Result<Option<SourceItem>, WriteError> {
        source::find(&self.connection, source, item)
    }

    /// The folder that the source had when it was last registered.
    pub fn source_path(&self, source: &str) -> Result<Option<String>, WriteError> {
        source::find_path(&self.connection, source)
    }

    /// What identifies the item in the database, so that a log can name it without its path.
    pub fn source_item_id(&self, source: &str, item: &str) -> Result<Option<i64>, WriteError> {
        source::find_id(&self.connection, source, item)
    }

    /// Everything a collector needs to carry on, in the order of the items' names.
    pub fn source_items(&self, source: &str) -> Result<Vec<SourceItem>, WriteError> {
        source::list(&self.connection, source)
    }

    /// What each item had to skip, by name. Items that this parser is still to read again are left out, because it may know
    /// what an older one had to skip.
    pub fn skipped(
        &self,
        source: &str,
        parser_version: u32,
    ) -> Result<BTreeMap<String, Vec<SkippedCount>>, WriteError> {
        skipped::list(&self.connection, source, parser_version)
    }

    pub fn skipped_in(&self, source: &str, item: &str) -> Result<Vec<SkippedCount>, WriteError> {
        skipped::list_in(&self.connection, source, item)
    }

    /// `None` if nothing has ever been stored.
    pub fn last_change(&self) -> Result<Option<LastChange>, WriteError> {
        changes::last(&self.connection)
    }

    fn write<T>(&mut self, work: impl FnOnce(&mut Writer<'_>) -> Result<T, WriteError>) -> Result<T, WriteError> {
        self.write_by(changes::read_clock, work)
    }

    fn write_by<T>(
        &mut self,
        clock: impl FnOnce() -> Result<Timestamp, WriteError>,
        work: impl FnOnce(&mut Writer<'_>) -> Result<T, WriteError>,
    ) -> Result<T, WriteError> {
        // Left empty unless the transaction commits, because the caches could name rows that were rolled back.
        let mut caches = mem::take(&mut self.caches);
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut writer = Writer {
            connection: &transaction,
            caches: &mut caches,
            changes: Changes::load(&transaction)?,
        };
        let result = work(&mut writer)?;
        let has_changes = writer.changes.any();
        writer.changes.save(&transaction, self.has_write_run, clock)?;
        transaction.commit()?;
        self.has_write_run |= has_changes;
        self.caches = caches;
        Ok(result)
    }
}

struct Writer<'a> {
    connection: &'a Connection,
    caches: &'a mut Caches,
    changes: Changes,
}

impl Writer<'_> {
    fn apply(&mut self, batch: &Batch) -> Result<(), WriteError> {
        let item = &self.store_item(batch)?;
        for session in &batch.sessions {
            self.store_session(item, session)?;
        }
        if item.is_upgraded {
            self.combine_sessions_of(item)?;
        }
        for thread in &batch.threads {
            self.store_thread(item, thread)?;
        }
        for turn in &batch.turns {
            self.store_turn(item, turn)?;
        }
        for span in &batch.turn_spans {
            self.store_turn_span(item, span)?;
        }
        for message in &batch.messages {
            self.store_message(item, message)?;
        }
        for request in &batch.client_requests {
            self.store_client_request(item, request)?;
        }
        for start in &batch.tool_starts {
            self.store_tool_start(item, start)?;
        }
        for result in &batch.tool_results {
            self.store_tool_result(item, result)?;
        }
        for compaction in &batch.compactions {
            self.store_compaction(item, compaction)?;
        }
        for total in &batch.recorded_totals {
            self.store_recorded_total(item, total)?;
        }
        for skipped in &batch.skipped {
            self.store_skipped(item, skipped)?;
        }
        Ok(())
    }

    fn find<T>(
        &self,
        sql: &str,
        params: impl Params,
        read: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Option<T>, WriteError> {
        Ok(self
            .connection
            .prepare_cached(sql)?
            .query_row(params, read)
            .optional()?)
    }

    fn list<T>(
        &self,
        sql: &str,
        params: impl Params,
        read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, WriteError> {
        let mut statement = self.connection.prepare_cached(sql)?;
        let rows = statement.query_map(params, read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn execute(&self, sql: &str, params: impl Params) -> Result<(), WriteError> {
        self.connection.prepare_cached(sql)?.execute(params)?;
        Ok(())
    }

    fn insert(&self, sql: &str, params: impl Params) -> Result<i64, WriteError> {
        Ok(self.connection.prepare_cached(sql)?.insert(params)?)
    }
}

fn integer(value: u64) -> Result<i64, WriteError> {
    i64::try_from(value).map_err(|_| WriteError::NumberTooLarge)
}

fn optional_integer(value: Option<u64>) -> Result<Option<i64>, WriteError> {
    value.map(integer).transpose()
}

fn prefer<T>(first: bool, one: Option<T>, other: Option<T>) -> Option<T> {
    if first { one.or(other) } else { other.or(one) }
}
