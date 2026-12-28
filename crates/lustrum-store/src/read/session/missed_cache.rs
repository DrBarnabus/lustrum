use std::collections::{HashMap, hash_map::Entry};

use lustrum_model::findings::MissedCache;
use rusqlite::Row;

use super::{Snapshot, rows};
use crate::{
    ReadError,
    price::{self, StoredPrice, Usage},
};

/// Looks up messages with a low cache hit rate, and keeps every price that it has read.
#[derive(Debug)]
pub struct MissedCaches<'a> {
    snapshot: &'a Snapshot<'a>,
    prices: HashMap<i64, StoredPrice>,
}

impl<'a> MissedCaches<'a> {
    pub fn new(snapshot: &'a Snapshot<'a>) -> Self {
        Self {
            snapshot,
            prices: HashMap::new(),
        }
    }

    /// Prices each step as it was priced when it was stored. It is an error if the message has no step.
    pub fn look_up(&mut self, message_id: i64) -> Result<MissedCache, ReadError> {
        let mut statement = self.snapshot.transaction.prepare_cached(rows::STEPS_OF_MESSAGE)?;
        let mut steps = statement.query([message_id])?;
        let first = steps.next()?.ok_or(ReadError::UnexpectedValue)?;
        let message_id = first.get("external_id")?;
        let mut avoidable_nanodollars = self.avoidable(first)?;
        while let Some(step) = steps.next()? {
            let more = self.avoidable(step)?;
            avoidable_nanodollars = avoidable_nanodollars
                .zip(more)
                .and_then(|(sum, more)| sum.checked_add(more));
        }
        Ok(MissedCache {
            message_id,
            avoidable_nanodollars,
        })
    }

    fn avoidable(&mut self, step: &Row<'_>) -> Result<Option<u64>, ReadError> {
        let Some(price_id) = step.get("price_id")? else {
            return Ok(None);
        };
        let price = match self.prices.entry(price_id) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(unknown) => unknown.insert(price::find(&self.snapshot.transaction, price_id)?),
        };
        let above = price.cost_above_cache_reads(&Usage::read(step)?);
        Ok(above.and_then(|above| u64::try_from(above).ok()))
    }
}
