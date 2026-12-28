//! Dates as they are given on the command line, which are local to the system's time zone.

use std::{str::FromStr, sync::OnceLock};

use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};

use crate::output;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateArgument {
    All,
    /// This many days, the last of which is today.
    Last(u8),
    On(Date),
}

impl FromStr for DateArgument {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "all" => Ok(Self::All),
            "today" => Ok(Self::Last(1)),
            "7d" => Ok(Self::Last(7)),
            "30d" => Ok(Self::Last(30)),
            _ => Some(text)
                .filter(|text| text.len() == "YYYY-MM-DD".len())
                .and_then(|text| text.parse().ok())
                .map(Self::On)
                .ok_or("expected today, 7d, 30d, all or a date as YYYY-MM-DD"),
        }
    }
}

impl DateArgument {
    /// The day that is meant, or `None` for no limit. Of several days, it is the first.
    pub fn day(self, today: Date) -> Option<Date> {
        match self {
            Self::All => None,
            Self::Last(days) => Some(today.saturating_sub(i64::from(days.saturating_sub(1)).days())),
            Self::On(date) => Some(date),
        }
    }
}

pub fn today_in(zone: &TimeZone, now: Timestamp) -> Date {
    zone.to_datetime(now).date()
}

/// As RFC 3339, or `None` for a time that is too far in the past or future to be written.
pub fn utc(at: i64) -> Option<String> {
    Timestamp::from_millisecond(at).ok().map(|at| at.to_string())
}

pub const LONG_TIME: &str = "%Y-%m-%d %H:%M";
/// A time within lists, without its year.
pub const SHORT_TIME: &str = "%m-%d %H:%M";

/// A time that may be unknown, written in `zone` by a `strftime` pattern.
pub fn local(at: Option<i64>, zone: &TimeZone, pattern: &str) -> String {
    let at = at.and_then(|at| Timestamp::from_millisecond(at).ok());
    at.map_or_else(
        || "an unknown time".to_owned(),
        |at| zone.to_datetime(at).strftime(pattern).to_string(),
    )
}

/// A time zone that the service knows by its IANA name.
#[derive(Debug, Clone)]
pub struct LocalZone {
    pub zone: TimeZone,
    pub name: String,
}

impl LocalZone {
    /// `None` if the zone has no name.
    fn named(zone: TimeZone) -> Option<Self> {
        let name = zone.iana_name().filter(|_| !zone.is_unknown())?.to_owned();
        Some(Self { zone, name })
    }

    fn utc() -> Self {
        Self {
            zone: TimeZone::UTC,
            name: "UTC".to_owned(),
        }
    }
}

/// The system's time zone, or UTC with a warning, given once, if its name can't be told.
pub fn local_zone() -> &'static LocalZone {
    static ZONE: OnceLock<LocalZone> = OnceLock::new();
    ZONE.get_or_init(|| {
        LocalZone::named(TimeZone::system()).unwrap_or_else(|| {
            output::warn(
                "the name of the system's time zone can't be told, so dates and times are in UTC. Set TZ to a name such \
                 as Europe/London.",
            );
            LocalZone::utc()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_day(argument: &str, now: &str, zone: &str) -> Option<String> {
        let zone = TimeZone::get(zone).unwrap();
        let today = today_in(&zone, now.parse().unwrap());
        let argument: DateArgument = argument.parse().unwrap();
        argument.day(today).map(|date| date.to_string())
    }

    #[test]
    fn today_is_the_local_day_either_side_of_midnight() {
        for (now, zone, today) in [
            ("2026-07-01T22:59:59Z", "Europe/London", "2026-07-01"),
            ("2026-07-01T23:00:00Z", "Europe/London", "2026-07-02"),
            ("2026-12-31T23:59:59Z", "Europe/London", "2026-12-31"),
            ("2026-01-01T04:59:59Z", "America/New_York", "2025-12-31"),
            ("2026-01-01T10:00:00Z", "Pacific/Kiritimati", "2026-01-02"),
        ] {
            assert_eq!(first_day("today", now, zone).as_deref(), Some(today), "{now} {zone}");
        }
    }

    #[test]
    fn days_are_counted_across_the_change_to_summer_time() {
        for (now, first) in [
            // The clocks went forward on the 29th of March, so the last hour of the 28th is the first of the 29th in UTC.
            ("2026-03-29T23:30:00Z", "2026-03-24"),
            ("2026-03-29T22:30:00Z", "2026-03-23"),
            ("2026-10-25T23:30:00Z", "2026-10-19"),
        ] {
            assert_eq!(first_day("7d", now, "Europe/London").as_deref(), Some(first), "{now}");
        }
    }

    #[test]
    fn a_period_includes_today_and_all_has_no_first_day() {
        let now = "2026-12-28T12:00:00Z";

        assert_eq!(first_day("30d", now, "UTC").as_deref(), Some("2026-11-29"));
        assert_eq!(first_day("2026-02-28", now, "UTC").as_deref(), Some("2026-02-28"));
        assert_eq!(first_day("all", now, "UTC"), None);
    }

    #[test]
    fn only_a_zone_with_a_name_can_be_used() {
        let named = LocalZone::named(TimeZone::get("Europe/London").unwrap());
        let rules = TimeZone::posix("GMT0BST,M3.5.0/1,M10.5.0").unwrap();

        assert_eq!(named.unwrap().name, "Europe/London");
        assert!(LocalZone::named(rules).is_none());
        assert!(LocalZone::named(TimeZone::unknown()).is_none());
    }

    #[test]
    fn anything_else_is_not_a_date() {
        for text in [
            "",
            "7",
            "14d",
            "yesterday",
            "2026-02-30",
            "20260101",
            "2026-01-01T10",
            "Today",
        ] {
            assert!(text.parse::<DateArgument>().is_err(), "{text}");
        }
    }
}
