use std::ops::Bound;

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use lustrum_model::{DateRange, ReindexRequest};
use lustrum_protocol::RequestError;

use crate::{collecting::Rereader, server::ChangeFeed, status::StatusBoard};

/// In milliseconds since the Unix epoch.
pub type During = (Bound<i64>, Bound<i64>);

/// Lets every source that is meant read its files again after what it is doing now.
pub fn begin(
    request: ReindexRequest,
    status: &StatusBoard,
    changes: &ChangeFeed,
    rereader: &Rereader,
) -> Result<(), RequestError> {
    let during = moments_of(request.dates, &request.time_zone)?;
    let now = Timestamp::now().as_millisecond();
    let source = request.source.as_deref();
    let is_first = status.note_reindex(source, now).ok_or(RequestError::UnknownSource)?;
    changes.tell_of_status(status);
    if is_first {
        tracing::info!(source, "a client asked to have what there is read again");
    }
    if rereader.read_again(request.source, during) {
        Ok(())
    } else {
        Err(RequestError::Stopping)
    }
}

fn moments_of(dates: DateRange, time_zone: &str) -> Result<During, RequestError> {
    let zone = TimeZone::get(time_zone).ok().filter(|zone| !zone.is_unknown());
    let zone = zone.ok_or(RequestError::UnknownTimeZone)?;
    if dates.first.zip(dates.last).is_some_and(|(first, last)| first > last) {
        return Err(RequestError::DatesOutOfOrder);
    }
    let start_of = |date: Date| {
        let start = date.to_zoned_datetime(zone.clone()).ok();
        let start = start.ok_or(RequestError::DateOutOfRange)?;
        Ok::<_, RequestError>(start.timestamp().as_millisecond())
    };
    let start = dates.first.map(start_of).transpose()?;
    let after = dates
        .last
        .map(|last| last.tomorrow().map_err(|_| RequestError::DateOutOfRange));
    let end = after.transpose()?.map(start_of).transpose()?;
    Ok((
        start.map_or(Bound::Unbounded, Bound::Included),
        end.map_or(Bound::Unbounded, Bound::Excluded),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moments(first: Option<&str>, last: Option<&str>, time_zone: &str) -> Result<During, RequestError> {
        let date = |date: Option<&str>| date.map(|date| date.parse().unwrap());
        let dates = DateRange {
            first: date(first),
            last: date(last),
        };
        moments_of(dates, time_zone)
    }

    fn at(moment: &str) -> i64 {
        moment.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn dates_are_whole_days_in_their_time_zone() {
        assert_eq!(
            moments(Some("2026-07-01"), Some("2026-07-02"), "Europe/London"),
            Ok((
                Bound::Included(at("2026-06-30T23:00:00Z")),
                Bound::Excluded(at("2026-07-02T23:00:00Z"))
            ))
        );
        assert_eq!(
            moments(None, Some("2026-12-26"), "UTC"),
            Ok((Bound::Unbounded, Bound::Excluded(at("2026-12-27T00:00:00Z"))))
        );
        assert_eq!(moments(None, None, "UTC"), Ok((Bound::Unbounded, Bound::Unbounded)));
    }

    #[test]
    fn dates_that_make_no_sense_are_refused() {
        for (first, last, time_zone, error) in [
            (None, None, "Orchard/Shed", RequestError::UnknownTimeZone),
            (None, None, "Etc/Unknown", RequestError::UnknownTimeZone),
            (
                Some("2026-07-02"),
                Some("2026-07-01"),
                "UTC",
                RequestError::DatesOutOfOrder,
            ),
            (None, Some("9999-12-31"), "UTC", RequestError::DateOutOfRange),
            (Some("-009999-01-01"), None, "Asia/Tokyo", RequestError::DateOutOfRange),
        ] {
            assert_eq!(moments(first, last, time_zone), Err(error), "{first:?} {last:?}");
        }
    }
}
