use std::{collections::BTreeMap, path::Path};

use jiff::{Timestamp as Moment, ToSpan, civil::Date, tz::TimeZone};
use lustrum_model::{Batch, DateRange, Message, Timestamp};
use lustrum_store::{ReadOnlyStore, rows};

use crate::{error::Error, requests::TIME_ZONE};

pub fn of_batch(batch: &Batch) -> u64 {
    let of_message = |message: &Message| 1 + message.tool_calls.len() as u64;
    batch.messages.iter().map(of_message).sum()
}

pub struct EventsByDay(BTreeMap<Date, u64>);

impl EventsByDay {
    pub fn count(database: &Path) -> Result<Self, Error> {
        let time_zone = TimeZone::get(TIME_ZONE)?;
        let mut days = BTreeMap::new();
        let mut add = |at: Timestamp| -> Result<(), Error> {
            let day = time_zone.to_datetime(Moment::from_millisecond(at)?).date();
            *days.entry(day).or_default() += 1;
            Ok(())
        };
        let mut store = ReadOnlyStore::open(database)?;
        let snapshot = store.snapshot()?;
        snapshot.all(|message: rows::Message| add(message.occurred_at))?;
        snapshot.all(|call: rows::ToolCall| call.started_at.map_or(Ok(()), &mut add))?;
        Ok(Self(days))
    }

    pub fn within(&self, dates: DateRange) -> u64 {
        let is_within =
            |day: &Date| dates.first.is_none_or(|first| first <= *day) && dates.last.is_none_or(|last| *day <= last);
        let days = self.0.iter().filter(|(day, _)| is_within(day));
        days.map(|(_, events)| events).sum()
    }

    /// In as many whole days just before the range, unless it is open.
    pub fn before(&self, dates: DateRange) -> Result<Option<u64>, Error> {
        let (Some(first), Some(last)) = (dates.first, dates.last) else {
            return Ok(None);
        };
        let days = first.until(last)?.get_days() + 1;
        Ok(Some(self.within(DateRange {
            first: Some(first.checked_sub(days.days())?),
            last: Some(first.yesterday()?),
        })))
    }

    pub fn busiest_week(&self) -> Result<DateRange, Error> {
        let mut weeks = Vec::new();
        for &first in self.0.keys() {
            let dates = DateRange {
                first: Some(first),
                last: Some(first.checked_add(6.days())?),
            };
            weeks.push((self.within(dates), dates));
        }
        let busiest = weeks.into_iter().max_by_key(|(events, _)| *events);
        Ok(busiest.ok_or(Error::Unexpected("the dataset has no events"))?.1)
    }
}
