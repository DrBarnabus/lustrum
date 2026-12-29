use std::ops::{Range, RangeInclusive};

use jiff::{
    Timestamp as Moment, ToSpan,
    civil::{Date, DateTime, Time},
    tz::TimeZone,
};
use lustrum_model::Timestamp;

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const DISTANCES: [i64; 28] = [
    100,
    200,
    500,
    SECOND,
    2 * SECOND,
    5 * SECOND,
    10 * SECOND,
    15 * SECOND,
    30 * SECOND,
    MINUTE,
    2 * MINUTE,
    5 * MINUTE,
    10 * MINUTE,
    15 * MINUTE,
    30 * MINUTE,
    HOUR,
    2 * HOUR,
    3 * HOUR,
    6 * HOUR,
    12 * HOUR,
    DAY,
    2 * DAY,
    7 * DAY,
    14 * DAY,
    28 * DAY,
    91 * DAY,
    182 * DAY,
    364 * DAY,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tick {
    pub at: Timestamp,
    pub label: String,
}

pub fn ticks(shown: &Range<f64>, zone: &TimeZone, most: usize) -> Vec<Tick> {
    let length = shown.end - shown.start;
    let is_far_enough = |distance: &&i64| length / **distance as f64 <= most as f64;
    let Some(distance) = DISTANCES.iter().find(is_far_enough).or(DISTANCES.last()) else {
        return Vec::new();
    };
    let Some((start, end)) = local(shown.start, zone).zip(local(shown.end, zone)) else {
        return Vec::new();
    };
    // When the clocks go back, the end can be the earlier of the two.
    let (first, last) = (start.min(end), start.max(end));
    let mut ticks: Vec<Tick> = Vec::new();
    let mut day = first.date();
    while day <= last.date() {
        for of_day in times_of_day(day, *distance, first..=last) {
            // A local time that the clocks skipped falls on the same moment as a later one.
            let Ok(at) = zone.to_timestamp(of_day) else {
                continue;
            };
            let at = at.as_millisecond();
            let is_shown = (shown.start..=shown.end).contains(&(at as f64));
            if is_shown && ticks.last().is_none_or(|last| last.at < at) {
                ticks.push(Tick {
                    at,
                    label: label(of_day, *distance),
                });
            }
        }
        let Ok(next) = day.tomorrow() else { break };
        day = next;
    }
    ticks
}

fn local(at: f64, zone: &TimeZone) -> Option<DateTime> {
    let at = Moment::from_millisecond(at as i64).ok()?;
    Some(zone.to_datetime(at))
}

fn times_of_day(day: Date, distance: i64, shown: RangeInclusive<DateTime>) -> impl Iterator<Item = DateTime> {
    let midnight = day.to_datetime(Time::midnight());
    let days = distance / DAY;
    let is_marked = days == 0 || day.duration_since(Date::ZERO).as_hours() / 24 % days == 0;
    let count = if is_marked { (DAY / distance).max(1) } else { 0 };
    let number_of = |at: &DateTime| (at.duration_since(midnight).as_millis() / i128::from(distance)) as i64;
    let numbers = number_of(shown.start()).max(0)..count.min(number_of(shown.end()) + 1);
    numbers.filter_map(move |number| midnight.checked_add((number * distance).milliseconds()).ok())
}

fn label(at: DateTime, distance: i64) -> String {
    let pattern = if at.time() == Time::midnight() {
        "%-d %b"
    } else if distance < SECOND {
        "%H:%M:%S%.1f"
    } else if distance < MINUTE {
        "%H:%M:%S"
    } else {
        "%H:%M"
    };
    at.strftime(pattern).to_string()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn london() -> TimeZone {
        TimeZone::get("Europe/London").unwrap()
    }

    fn labels(from: &str, to: &str, most: usize) -> Vec<String> {
        let at = |text: &str| {
            let at: DateTime = text.parse().unwrap();
            london().to_timestamp(at).unwrap().as_millisecond() as f64
        };
        let ticks = ticks(&(at(from)..at(to)), &london(), most);
        ticks.into_iter().map(|tick| tick.label).collect()
    }

    #[test]
    fn times_are_round_and_local() {
        for (from, to, expected) in [
            (
                "2026-07-22T14:18",
                "2026-07-22T14:50",
                &["14:20", "14:25", "14:30", "14:35", "14:40", "14:45", "14:50"][..],
            ),
            (
                "2026-12-22T09:12",
                "2026-12-22T12:40",
                &["09:30", "10:00", "10:30", "11:00", "11:30", "12:00", "12:30"],
            ),
            (
                "2026-12-22T09:12:01.850",
                "2026-12-22T09:12:03",
                &[
                    "09:12:02.0",
                    "09:12:02.2",
                    "09:12:02.4",
                    "09:12:02.6",
                    "09:12:02.8",
                    "09:12:03.0",
                ],
            ),
            (
                "2026-12-22T09:12:01",
                "2026-12-22T09:12:07",
                &[
                    "09:12:01", "09:12:02", "09:12:03", "09:12:04", "09:12:05", "09:12:06", "09:12:07",
                ],
            ),
            (
                "2026-12-22T09:12",
                "2026-12-22T09:18",
                &["09:12", "09:13", "09:14", "09:15", "09:16", "09:17", "09:18"],
            ),
            (
                "2026-12-22T21:00",
                "2026-12-24T05:00",
                &["23 Dec", "06:00", "12:00", "18:00", "24 Dec"],
            ),
            (
                "2026-12-22T21:00",
                "2026-12-25T05:00",
                &["23 Dec", "12:00", "24 Dec", "12:00", "25 Dec"],
            ),
        ] {
            assert_eq!(labels(from, to, 7), expected, "{from}");
        }
    }

    #[test]
    fn a_night_on_which_the_clocks_change_has_no_time_twice() {
        assert_eq!(
            labels("2026-03-29T00:00", "2026-03-29T04:00", 5),
            ["29 Mar", "01:00", "03:00", "04:00"]
        );
        assert_eq!(
            labels("2026-10-25T00:00", "2026-10-25T04:00", 5),
            ["25 Oct", "01:00", "02:00", "03:00", "04:00"]
        );
    }

    #[test]
    fn a_session_of_years_still_has_an_axis() {
        assert!(!labels("2020-01-01T00:00", "2026-12-25T00:00", 7).is_empty());
    }

    /// From less than a second to decades, a few per cent apart, so that every distance between ticks is chosen.
    #[test]
    fn each_label_is_the_time_of_its_tick_and_the_ticks_are_about_as_close_as_there_is_room_for() {
        const MOST: usize = 40;
        let mut length = 200.0;
        let mut start = 1_797_948_000_089_i64;
        while length < MOST as f64 * (364 * DAY) as f64 {
            let shown = start as f64..start as f64 + length;
            let ticks = ticks(&shown, &TimeZone::UTC, MOST);

            for tick in &ticks {
                let of_day = tick.at.rem_euclid(DAY);
                let units = [HOUR, MINUTE, SECOND];
                let written = tick.label.split(':').zip(units);
                let written =
                    written.map(|(part, unit)| part.parse::<f64>().map(|part| (part * unit as f64).round() as i64));
                let written = written.sum::<Result<i64, _>>().unwrap_or(0);
                assert_eq!(written, of_day, "{} of {length}", tick.label);
            }
            let room = length / MOST as f64;
            let days = room / DAY as f64;
            let farthest = if (2.0..7.0).contains(&days) || (28.0..91.0).contains(&days) {
                3.5
            } else {
                2.5
            };
            let least = (length / (room * farthest).max(100.0)) as usize;
            assert!((least..=MOST + 1).contains(&ticks.len()), "{} of {length}", ticks.len());

            length *= 1.03;
            start += 1_234_567;
        }
    }

    proptest! {
        #[test]
        fn there_are_never_too_many(start in 0..2_000_000_000_000_i64, length in 1000.0..1e10, most in 3..15_usize) {
            let shown = start as f64..start as f64 + length;
            let ticks = ticks(&shown, &london(), most);
            prop_assert!(ticks.len() <= most + 2, "{}", ticks.len());
            prop_assert!(ticks.is_sorted_by(|one, next| one.at < next.at));
        }
    }
}
