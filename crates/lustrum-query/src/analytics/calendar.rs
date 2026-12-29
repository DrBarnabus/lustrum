use std::ops::Range;

use jiff::{
    ToSpan,
    civil::Date,
    tz::{AmbiguousOffset, TimeZone},
};
use lustrum_model::{BucketSize, Period, Timestamp};

use crate::QueryError;

const HOUR_MS: i64 = 3_600_000;

pub struct Calendar {
    zone: TimeZone,
}

pub struct LocalHour {
    /// From Monday, which is 0.
    pub weekday: usize,
    pub hour: usize,
    /// When the clocks show another hour, or change.
    pub ends_at: Timestamp,
}

impl Calendar {
    pub fn new(zone: &str) -> Result<Self, QueryError> {
        match TimeZone::get(zone) {
            Ok(found) if !found.is_unknown() => Ok(Self { zone: found }),
            _ => Err(QueryError::UnknownTimeZone(zone.to_owned())),
        }
    }

    pub fn date_of(&self, at: Timestamp) -> Result<Date, QueryError> {
        Ok(self.zone.to_datetime(jiff::Timestamp::from_millisecond(at)?).date())
    }

    /// The first moment of a date, which isn't midnight if the clocks skip it.
    fn day_starts_at(&self, date: Date) -> Result<Timestamp, QueryError> {
        let start = date.to_zoned_datetime(self.zone.clone())?;
        Ok(start.timestamp().as_millisecond())
    }

    /// When the clocks first show the same time of day on another date, or skip it.
    pub fn same_time_on(&self, date: Date, at: Timestamp) -> Result<Timestamp, QueryError> {
        let time = self.zone.to_datetime(jiff::Timestamp::from_millisecond(at)?).time();
        let local = self.zone.to_ambiguous_timestamp(date.to_datetime(time));
        let is_skipped = matches!(local.offset(), AmbiguousOffset::Gap { .. });
        let earliest = local.earlier()?;
        let clock_change = self.zone.following(earliest).next().filter(|_| is_skipped);
        Ok(clock_change
            .map_or(earliest, |change| change.timestamp())
            .as_millisecond())
    }

    pub fn range(&self, period: Period) -> Result<Range<Timestamp>, QueryError> {
        Ok(self.day_starts_at(period.first)?..self.day_starts_at(period.last.tomorrow()?)?)
    }

    pub fn buckets(&self, period: Period, size: BucketSize) -> Result<Vec<Timestamp>, QueryError> {
        let range = self.range(period)?;
        let mut starts = Vec::new();
        if size == BucketSize::Hour {
            let mut at = range.start;
            while at < range.end {
                starts.push(at);
                at = self.local_hour(at)?.ends_at;
            }
            return Ok(starts);
        }
        let mut date = period.first;
        while date <= period.last {
            starts.push(self.day_starts_at(date)?);
            date = match size {
                BucketSize::Hour | BucketSize::Day => date.tomorrow()?,
                BucketSize::Week => date.checked_add((7 - i64::from(date.weekday().to_monday_zero_offset())).days())?,
                BucketSize::Month => date.first_of_month().checked_add(1.month())?,
            };
        }
        // A zone that moves across the date line can skip a whole day.
        starts.dedup();
        starts.retain(|&start| start < range.end);
        Ok(starts)
    }

    /// The parts of a range that are in the hours chosen, in order. None of them touch.
    pub fn chosen_hours(
        &self,
        range: &Range<Timestamp>,
        is_chosen: impl Fn(&LocalHour) -> bool,
    ) -> Result<Vec<Range<Timestamp>>, QueryError> {
        let mut chosen: Vec<Range<Timestamp>> = Vec::new();
        let mut at = range.start;
        while at < range.end {
            let hour = self.local_hour(at)?;
            if is_chosen(&hour) {
                match chosen.last_mut() {
                    Some(last) if last.end == at => last.end = hour.ends_at,
                    _ => chosen.push(at..hour.ends_at),
                }
            }
            at = hour.ends_at;
        }
        Ok(chosen)
    }

    pub fn local_hour(&self, at: Timestamp) -> Result<LocalHour, QueryError> {
        let moment = jiff::Timestamp::from_millisecond(at)?;
        let local = self.zone.to_datetime(moment);
        let offset_ms = i64::from(self.zone.to_offset(moment).seconds()) * 1_000;
        let next_hour = at + HOUR_MS - (at + offset_ms).rem_euclid(HOUR_MS);
        let clock_change = self.zone.following(moment).next();
        let clock_change = clock_change.map_or(i64::MAX, |change| change.timestamp().as_millisecond());
        Ok(LocalHour {
            weekday: usize::from(local.weekday().to_monday_zero_offset().unsigned_abs()),
            hour: usize::from(local.hour().unsigned_abs()),
            ends_at: next_hour.min(clock_change),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn starts(zone: &str, day: &str, size: BucketSize) -> (Vec<String>, String) {
        let calendar = Calendar::new(zone).unwrap();
        let day = day.parse().unwrap();
        let period = Period { first: day, last: day };
        let text = |at| jiff::Timestamp::from_millisecond(at).unwrap().to_string();
        let starts = calendar.buckets(period, size).unwrap();
        let end = calendar.range(period).unwrap().end;
        (starts.into_iter().map(text).collect(), text(end))
    }

    #[test]
    fn a_day_starts_at_its_first_moment() {
        // Cairo's clocks skip from midnight to one.
        let (day, end) = starts("Africa/Cairo", "2026-04-24", BucketSize::Day);
        assert_eq!(
            (day, end.as_str()),
            (vec!["2026-04-23T22:00:00Z".to_owned()], "2026-04-24T21:00:00Z")
        );
        // Havana's go back from one to midnight, so midnight comes twice.
        let (day, end) = starts("America/Havana", "2024-11-03", BucketSize::Day);
        assert_eq!(
            (day, end.as_str()),
            (vec!["2024-11-03T04:00:00Z".to_owned()], "2024-11-04T05:00:00Z")
        );
    }

    #[test]
    fn a_change_of_the_clocks_starts_a_bucket() {
        // Lord Howe's clocks go back from 02:00 to 01:30.
        let (hours, end) = starts("Australia/Lord_Howe", "2026-04-05", BucketSize::Hour);
        assert_eq!(hours.len(), 25);
        assert_eq!(
            hours[1..4],
            ["2026-04-04T14:00:00Z", "2026-04-04T15:00:00Z", "2026-04-04T15:30:00Z"]
        );
        assert_eq!(end, "2026-04-05T13:30:00Z");
        // Chatham's go back from 03:45 to 02:45, in the middle of an hour.
        let (hours, _) = starts("Pacific/Chatham", "2026-04-05", BucketSize::Hour);
        assert_eq!(
            hours[3..6],
            ["2026-04-04T13:15:00Z", "2026-04-04T14:00:00Z", "2026-04-04T14:15:00Z"]
        );
    }

    #[test]
    fn chosen_hours_are_joined_where_they_touch() {
        let chosen = |zone: &str, first: &str, last: &str, hours: &[usize]| {
            let calendar = Calendar::new(zone).unwrap();
            let period = Period {
                first: first.parse().unwrap(),
                last: last.parse().unwrap(),
            };
            let range = calendar.range(period).unwrap();
            let chosen = calendar.chosen_hours(&range, |local| hours.contains(&local.hour));
            let text = |at| jiff::Timestamp::from_millisecond(at).unwrap().to_string();
            let chosen = chosen.unwrap().into_iter();
            chosen
                .map(|hours| (text(hours.start), text(hours.end)))
                .collect::<Vec<_>>()
        };
        let hours = |start: &str, end: &str| (start.to_owned(), end.to_owned());
        // Midnight touches the hour before it, but not those at the ends of the period.
        assert_eq!(
            chosen("Asia/Kolkata", "2026-10-25", "2026-10-26", &[0, 23]),
            [
                hours("2026-10-24T18:30:00Z", "2026-10-24T19:30:00Z"),
                hours("2026-10-25T17:30:00Z", "2026-10-25T19:30:00Z"),
                hours("2026-10-26T17:30:00Z", "2026-10-26T18:30:00Z"),
            ]
        );
        // Lord Howe's clocks go back from 02:00 to 01:30.
        assert_eq!(
            chosen("Australia/Lord_Howe", "2026-04-05", "2026-04-05", &[1]),
            [hours("2026-04-04T14:00:00Z", "2026-04-04T15:30:00Z")]
        );
        // London's skip from one to two.
        assert_eq!(chosen("Europe/London", "2026-03-29", "2026-03-29", &[1]), []);
        assert_eq!(chosen("Europe/London", "2026-03-29", "2026-03-29", &[]), []);
    }

    #[test]
    fn a_time_of_day_that_is_skipped_or_repeated_has_one_moment() {
        let same_time = |zone: &str, date: &str, at: &str| {
            let at = at.parse::<jiff::Timestamp>().unwrap().as_millisecond();
            let moment = Calendar::new(zone).unwrap().same_time_on(date.parse().unwrap(), at);
            jiff::Timestamp::from_millisecond(moment.unwrap()).unwrap().to_string()
        };
        // 01:30 in London, both when it is winter and when it is summer.
        for (at, date, expected) in [
            ("2026-01-15T01:30:00Z", "2026-07-15", "2026-07-15T00:30:00Z"),
            // The clocks skip from one to two.
            ("2026-03-30T00:30:00Z", "2026-03-29", "2026-03-29T01:00:00Z"),
            // They go back from two to one.
            ("2026-10-26T01:30:00Z", "2026-10-25", "2026-10-25T00:30:00Z"),
            // The second time that they show it.
            ("2026-10-25T01:30:00Z", "2026-10-24", "2026-10-24T00:30:00Z"),
        ] {
            assert_eq!(same_time("Europe/London", date, at), expected);
        }
        // Apia went from the end of the 29th straight to the 31st.
        assert_eq!(
            same_time("Pacific/Apia", "2011-12-30", "2011-12-31T12:00:00Z"),
            "2011-12-30T10:00:00Z"
        );
    }

    #[test]
    fn a_day_that_never_happened_has_no_bucket() {
        let calendar = Calendar::new("Pacific/Apia").unwrap();
        let period = Period {
            first: "2011-12-29".parse().unwrap(),
            last: "2011-12-31".parse().unwrap(),
        };
        assert_eq!(calendar.buckets(period, BucketSize::Day).unwrap().len(), 2);
    }
}
