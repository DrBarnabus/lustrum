use std::ops::Range;

use jiff::{
    Timestamp as Moment, ToSpan,
    civil::{Date, DateTime},
    tz::TimeZone,
};
use lustrum_model::{BucketSize, Hour, Period, Timestamp};

use super::view::Direction;
use crate::data::Slice;

pub const MOST_BARS: usize = 120;

const FIRST_MONDAY: Date = Date::constant(1970, 1, 5);

/// Local time divided into equal parts, which begin at round times whatever is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Hours(i64),
    Days,
    Weeks(i64),
    Months(i64),
    Years(i64),
}

impl Step {
    /// Which part a time is in, counted from any one.
    pub fn number(self, at: DateTime) -> i64 {
        let date = at.date();
        let days = date.duration_since(FIRST_MONDAY).as_hours().div_euclid(24);
        match self {
            Self::Hours(hours) => days * 24 / hours + i64::from(at.hour()) / hours,
            Self::Days => days,
            Self::Weeks(weeks) => days.div_euclid(7 * weeks),
            Self::Months(months) => (i64::from(date.year()) * 12 + i64::from(date.month()) - 1).div_euclid(months),
            Self::Years(years) => i64::from(date.year()).div_euclid(years),
        }
    }

    fn larger_unit(self) -> Self {
        match self {
            Self::Hours(_) => Self::Days,
            Self::Days => Self::Weeks(1),
            Self::Weeks(_) => Self::Months(1),
            Self::Months(_) | Self::Years(_) => Self::Years(1),
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::Hours(_) => "hour",
            Self::Days => "day",
            Self::Weeks(_) => "week",
            Self::Months(_) => "month",
            Self::Years(_) => "year",
        }
    }
}

impl From<BucketSize> for Step {
    fn from(size: BucketSize) -> Self {
        match size {
            BucketSize::Hour => Self::Hours(1),
            BucketSize::Day => Self::Days,
            BucketSize::Week => Self::Weeks(1),
            BucketSize::Month => Self::Months(1),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Over,
    Running,
    ToCome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub starts_at: Timestamp,
    pub ends_at: Timestamp,
    pub start: DateTime,
    pub dates: Period,
    pub hour: Option<LocalHour>,
    pub phase: Phase,
    pub buckets: Range<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalHour {
    pub hour: Hour,
    zone: Option<String>,
}

impl LocalHour {
    /// It comes twice on its day, because the clocks go back.
    pub fn is_repeated(&self) -> bool {
        self.zone.is_some()
    }

    fn written_zone(&self) -> String {
        self.zone.as_ref().map(|zone| format!(" {zone}")).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Calendar {
    pub step: Step,
    pub spans: Vec<Span>,
    this_year: i16,
}

impl Calendar {
    /// `starts` are those of buckets that cover the period without gaps.
    pub fn new(
        size: BucketSize,
        starts: &[Timestamp],
        period: Option<Period>,
        now: Timestamp,
        zone: &TimeZone,
    ) -> Self {
        let spans = period.and_then(|period| spans(size, starts, period, now, zone));
        let (step, spans) = spans.unwrap_or_else(|| (size.into(), Vec::new()));
        let this_year = local(now, zone).map_or(0, |now| now.date().year());
        Self { step, spans, this_year }
    }

    pub fn find(&self, starts_at: Timestamp) -> Option<usize> {
        self.spans.binary_search_by_key(&starts_at, |span| span.starts_at).ok()
    }

    pub fn same(&self, earlier: &Self, bar: usize) -> Option<usize> {
        let starts_at = earlier.spans.get(bar)?.starts_at;
        // A day and its first hour start together.
        self.find(starts_at).filter(|_| self.step == earlier.step)
    }

    pub fn latest(&self) -> Option<usize> {
        let begun = self.spans.partition_point(|span| span.phase != Phase::ToCome);
        (!self.spans.is_empty()).then(|| begun.saturating_sub(1))
    }

    pub fn next(&self, bar: usize, direction: Direction) -> Option<usize> {
        let last = self.spans.len().checked_sub(1)?;
        match direction {
            Direction::Before => bar.checked_sub(1),
            Direction::After => Some(bar + 1).filter(|bar| *bar <= last),
            Direction::First => Some(0),
            Direction::Last => Some(last),
            Direction::Above | Direction::Below => None,
        }
    }

    pub fn slice(&self, bar: usize) -> Slice {
        let span = self.spans.get(bar);
        let hour = span.and_then(|span| span.hour.as_ref());
        Slice {
            dates: span.map(|span| span.dates),
            hours: hour.map(|hour| hour.hour).into_iter().collect(),
            ..Slice::default()
        }
    }

    /// The bar that a time is in, or the one nearest to it.
    pub fn nearest(&self, at: Timestamp) -> Option<usize> {
        let begun = self.spans.partition_point(|span| span.starts_at <= at);
        (!self.spans.is_empty()).then(|| begun.saturating_sub(1))
    }

    /// How many bars a time is after the start of the first one. That can be a part of one.
    pub fn position(&self, at: Timestamp) -> f32 {
        let begun = self.spans.partition_point(|span| span.starts_at <= at);
        let Some((bar, span)) = begun.checked_sub(1).and_then(|bar| Some((bar, self.spans.get(bar)?))) else {
            return 0.0;
        };
        let share = (at - span.starts_at) as f64 / (span.ends_at - span.starts_at).max(1) as f64;
        (bar as f64 + share.min(1.0)) as f32
    }

    /// Stays the same for as long as the bar stands for the same time.
    pub fn id(&self, bar: usize) -> String {
        let starts_at = self.spans.get(bar).map_or(0, |span| span.starts_at);
        format!("{} {starts_at}", self.step.unit())
    }

    pub fn words(&self, span: &Span) -> String {
        name(span, &Style::LONG, !self.is_this_year(span))
    }

    /// As part of a sentence, such as "on 17 Dec". Of an hour, only its start.
    pub fn short_words(&self, span: &Span) -> String {
        let name = dates(span.dates, &Style::WITHOUT_WEEKDAY, !self.is_this_year(span));
        if let Some(hour) = &span.hour {
            return format!("on {name}, {:02}:00{}", u8::from(hour.hour), hour.written_zone());
        }
        let preposition = if span.dates.first == span.dates.last {
            "on"
        } else if name.contains(" to ") {
            "from"
        } else {
            "in"
        };
        format!("{preposition} {name}")
    }

    fn is_this_year(&self, span: &Span) -> bool {
        [span.dates.first, span.dates.last].map(|date| date.year()) == [self.this_year; 2]
    }

    /// With its date, and with its year unless that is this one.
    pub fn time(&self, at: Timestamp, zone: &TimeZone) -> String {
        let Some(at) = local(at, zone) else {
            return String::new();
        };
        let year = if at.date().year() == self.this_year { "" } else { " %Y" };
        at.strftime(&format!("%-d %b{year}, %H:%M")).to_string()
    }

    pub fn period(&self) -> Option<String> {
        let period = Period {
            first: self.spans.first()?.dates.first,
            last: self.spans.last()?.dates.last,
        };
        Some(dates(period, &Style::LONG, true))
    }
}

impl Span {
    pub fn title(&self) -> String {
        name(self, &Style::SHORT, true)
    }
}

fn local(at: Timestamp, zone: &TimeZone) -> Option<DateTime> {
    Some(zone.to_datetime(Moment::from_millisecond(at).ok()?))
}

fn spans(
    size: BucketSize,
    starts: &[Timestamp],
    period: Period,
    now: Timestamp,
    zone: &TimeZone,
) -> Option<(Step, Vec<Span>)> {
    let local_starts: Vec<_> = starts.iter().map(|&at| local(at, zone)).collect::<Option<_>>()?;
    let ends_at = zone.to_timestamp(period.last.tomorrow().ok()?.to_datetime(jiff::civil::Time::midnight()));
    let ends_at = ends_at.ok()?.as_millisecond();

    let mut step = Step::from(size);
    // Two of an hour that comes twice have the same number.
    let mut groups: Vec<_> = (0..starts.len()).map(|bucket| bucket..bucket + 1).collect();
    while groups.len() > MOST_BARS && step != Step::Years(1) {
        step = step.larger_unit();
        let same = |one: &usize, other: &usize| {
            let number = |bucket: &usize| local_starts.get(*bucket).map(|start| step.number(*start));
            number(one) == number(other)
        };
        let buckets: Vec<_> = (0..starts.len()).collect();
        groups = buckets
            .chunk_by(same)
            .filter_map(|group| Some(*group.first()?..group.last()? + 1))
            .collect();
    }

    let spans = groups.into_iter().filter_map(|buckets| {
        let start = *local_starts.get(buckets.start)?;
        let starts_at = *starts.get(buckets.start)?;
        let ends_at = starts.get(buckets.end).copied().unwrap_or(ends_at);
        let first = start.date();
        let last = match step {
            Step::Hours(_) | Step::Days => first,
            _ => match local_starts.get(buckets.end) {
                Some(next) => next.date().yesterday().ok()?,
                None => period.last,
            },
        };
        Some(Span {
            starts_at,
            ends_at,
            start,
            dates: Period {
                first,
                last: last.max(first),
            },
            hour: matches!(step, Step::Hours(_))
                .then(|| local_hour(&local_starts, starts, buckets.start, zone))
                .flatten(),
            phase: if now >= ends_at {
                Phase::Over
            } else if now >= starts_at {
                Phase::Running
            } else {
                Phase::ToCome
            },
            buckets,
        })
    });
    Some((step, spans.collect()))
}

fn local_hour(local_starts: &[DateTime], starts: &[Timestamp], bucket: usize, zone: &TimeZone) -> Option<LocalHour> {
    let start = local_starts.get(bucket)?;
    let number = Step::Hours(1).number(*start);
    let neighbours = [bucket.checked_sub(1), bucket.checked_add(1)];
    let is_repeated = neighbours.into_iter().flatten().any(|neighbour| {
        let neighbour = local_starts.get(neighbour);
        neighbour.is_some_and(|start| Step::Hours(1).number(*start) == number)
    });
    let at = Moment::from_millisecond(*starts.get(bucket)?).ok()?;
    Some(LocalHour {
        hour: u8::try_from(start.hour()).ok()?.try_into().ok()?,
        zone: is_repeated.then(|| zone.to_offset_info(at).abbreviation().to_owned()),
    })
}

struct Style {
    weekday: &'static str,
    month: &'static str,
}

impl Style {
    const SHORT: Self = Self {
        weekday: "%a ",
        month: "%b",
    };
    const WITHOUT_WEEKDAY: Self = Self {
        weekday: "",
        month: "%b",
    };
    const LONG: Self = Self {
        weekday: "%A ",
        month: "%B",
    };
}

fn name(span: &Span, style: &Style, has_year: bool) -> String {
    let dates = dates(span.dates, style, has_year);
    let Some(hour) = &span.hour else {
        return dates;
    };
    format!("{dates}, {}{}", hours(hour.hour), hour.written_zone())
}

pub fn hours(hour: Hour) -> String {
    let hour = u8::from(hour);
    format!("{hour:02}:00 to {:02}:00", (hour + 1) % 24)
}

fn dates(Period { first, last }: Period, style: &Style, has_year: bool) -> String {
    let Style { weekday, month } = style;
    let write = |date: Date, pattern: &str| date.strftime(pattern).to_string();
    let year = if has_year { " %Y" } else { "" };
    let is_same_year = first.year() == last.year();
    let begins_year = (first.month(), first.day()) == (1, 1);
    let ends_year = (last.month(), last.day()) == (12, 31);
    if first == last {
        write(first, &format!("{weekday}%-d {month}{year}"))
    } else if begins_year && ends_year && is_same_year {
        write(first, "%Y")
    } else if first.day() == 1 && last == first.last_of_month() {
        write(first, &format!("%B{year}"))
    } else if (first.year(), first.month()) == (last.year(), last.month()) {
        format!(
            "{} to {}",
            write(first, "%-d"),
            write(last, &format!("%-d {month}{year}"))
        )
    } else if is_same_year {
        format!(
            "{} to {}",
            write(first, &format!("%-d {month}")),
            write(last, &format!("%-d {month}{year}"))
        )
    } else {
        let pattern = format!("%-d {month} %Y");
        format!("{} to {}", write(first, &pattern), write(last, &pattern))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tick {
    pub bar: usize,
    pub label: String,
}

pub fn ticks(calendar: &Calendar, bar_distance: f32, least_distance: f32) -> Vec<Tick> {
    let spans = &calendar.spans;
    let mut step = calendar.step;
    loop {
        let bars: Vec<_> = (0..spans.len()).filter(|&bar| begins(spans, bar, step)).collect();
        let is_wide_enough = bars.windows(2).all(|pair| match pair {
            [one, next] => (next - one) as f32 * bar_distance >= least_distance,
            _ => true,
        });
        if is_wide_enough {
            // Fewer days than a week may have no Monday.
            let bars = if bars.is_empty() && !spans.is_empty() {
                vec![0]
            } else {
                bars
            };
            let ticks = bars.into_iter().filter_map(|bar| {
                Some(Tick {
                    bar,
                    label: label(calendar, bar, step)?,
                })
            });
            return ticks.collect();
        }
        step = match step {
            Step::Hours(1) => Step::Hours(2),
            Step::Hours(2) => Step::Hours(3),
            Step::Hours(3) => Step::Hours(6),
            Step::Hours(6) => Step::Hours(12),
            Step::Weeks(1) => Step::Weeks(2),
            Step::Months(1) => Step::Months(2),
            Step::Months(2) => Step::Months(3),
            Step::Months(3) => Step::Months(6),
            Step::Years(1) => Step::Years(2),
            Step::Years(2) => Step::Years(5),
            Step::Years(years) => Step::Years(years * 2),
            _ => step.larger_unit(),
        };
    }
}

fn begins(spans: &[Span], bar: usize, step: Step) -> bool {
    let Some(span) = spans.get(bar) else { return false };
    let before = match bar.checked_sub(1).and_then(|before| spans.get(before)) {
        Some(before) => Some(before.start),
        None => span.start.checked_sub(1.nanosecond()).ok(),
    };
    before.is_none_or(|before| step.number(before) != step.number(span.start))
}

fn label(calendar: &Calendar, bar: usize, step: Step) -> Option<String> {
    let start = calendar.spans.get(bar)?.start;
    let begins = |step| begins(&calendar.spans, bar, step);
    let pattern = match (calendar.step, step) {
        (Step::Hours(_), _) if !begins(Step::Days) => "%H:%M",
        (Step::Hours(_) | Step::Days, _) | (Step::Weeks(_), Step::Weeks(_)) => "%-d %b",
        (_, Step::Years(_)) | (Step::Years(_), _) => "%Y",
        _ if begins(Step::Years(1)) => "%Y",
        _ => "%b",
    };
    Some(start.strftime(pattern).to_string())
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use proptest::prelude::*;

    use super::*;

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).unwrap()
    }

    fn at(date: Date, hour: i8, zone: &TimeZone) -> Timestamp {
        zone.to_timestamp(date.at(hour, 0, 0, 0)).unwrap().as_millisecond()
    }

    fn starts(size: BucketSize, period: Period, zone: &TimeZone) -> Vec<Timestamp> {
        let mut starts = Vec::new();
        let mut day = period.first;
        while day <= period.last {
            let start = at(day, 0, zone);
            starts.push(start);
            let next = day.tomorrow().unwrap();
            if size == BucketSize::Hour {
                let end = at(next, 0, zone);
                starts.extend(
                    (1..)
                        .map(|hour| start + hour * 3_600_000)
                        .take_while(|hour| *hour < end),
                );
            }
            day = match size {
                BucketSize::Hour | BucketSize::Day => next,
                BucketSize::Week => day
                    .checked_add((7 - i64::from(day.weekday().to_monday_zero_offset())).days())
                    .unwrap(),
                BucketSize::Month => day.last_of_month().tomorrow().unwrap(),
            };
        }
        starts
    }

    fn calendar(size: BucketSize, first: Date, last: Date, now: (Date, i8), zone_name: &str) -> Calendar {
        let zone = zone(zone_name);
        let period = Period { first, last };
        let starts = starts(size, period, &zone);
        Calendar::new(size, &starts, Some(period), at(now.0, now.1, &zone), &zone)
    }

    fn thirty_days() -> Calendar {
        let last = date(2026, 12, 29);
        calendar(BucketSize::Day, date(2026, 11, 30), last, (last, 16), "Europe/London")
    }

    fn labels(calendar: &Calendar, bar_distance: f32) -> Vec<String> {
        let ticks = ticks(calendar, bar_distance, 52.0);
        ticks.into_iter().map(|tick| tick.label).collect()
    }

    #[test]
    fn a_day_has_a_short_and_a_long_name() {
        let calendar = thirty_days();
        let last = calendar.spans.last().unwrap();
        assert_eq!(last.title(), "Tue 29 Dec 2026");
        assert_eq!(calendar.words(last), "Tuesday 29 December");
        assert_eq!(calendar.period().unwrap(), "30 November to 29 December 2026");
        assert_eq!(calendar.step.unit(), "day");
    }

    #[test]
    fn a_day_is_not_the_same_as_its_first_hour() {
        let day = date(2026, 12, 29);
        let [days, hours] =
            [BucketSize::Day, BucketSize::Hour].map(|size| calendar(size, day, day, (day, 16), "Europe/London"));
        assert_eq!(days.spans[0].starts_at, hours.spans[0].starts_at);
        assert_eq!((hours.same(&days, 0), hours.same(&hours, 0)), (None, Some(0)));
        assert_ne!(days.id(0), hours.id(0));
    }

    #[test]
    fn a_date_in_another_year_says_so() {
        let now = date(2027, 1, 4);
        let calendar = calendar(BucketSize::Day, date(2026, 12, 29), now, (now, 9), "UTC");
        assert_eq!(calendar.words(&calendar.spans[0]), "Tuesday 29 December 2026");
        assert_eq!(calendar.words(&calendar.spans[4]), "Saturday 2 January");
    }

    #[test]
    fn weeks_and_months_name_the_days_that_they_cover() {
        let now = (date(2026, 12, 29), 9);
        let weeks = calendar(BucketSize::Week, date(2026, 9, 2), now.0, now, "UTC");
        let titles: Vec<_> = weeks.spans.iter().map(Span::title).collect();
        assert_eq!(titles[0], "2 to 6 Sep 2026");
        assert_eq!(titles[1], "7 to 13 Sep 2026");
        assert_eq!(titles[4], "28 Sep to 4 Oct 2026");
        assert_eq!(titles.last().unwrap(), "28 to 29 Dec 2026");
        assert_eq!(weeks.words(&weeks.spans[4]), "28 September to 4 October");

        let months = calendar(BucketSize::Month, date(2024, 6, 15), now.0, now, "UTC");
        let titles: Vec<_> = months.spans.iter().map(Span::title).collect();
        assert_eq!(titles[0], "15 to 30 Jun 2024");
        assert_eq!(titles[1], "July 2024");
        assert_eq!(titles.last().unwrap(), "1 to 29 Dec 2026");
        assert_eq!(months.words(&months.spans[1]), "July 2024");
        assert_eq!(months.words(&months.spans[28]), "October");
    }

    #[test]
    fn a_week_across_the_new_year_has_both_years() {
        let now = (date(2027, 1, 10), 9);
        let weeks = calendar(BucketSize::Week, date(2026, 12, 21), now.0, now, "UTC");
        assert_eq!(weeks.spans[1].title(), "28 Dec 2026 to 3 Jan 2027");
    }

    #[test]
    fn an_hour_that_comes_twice_is_told_apart_by_the_name_of_its_zone() {
        let day = date(2026, 10, 25);
        let hours = calendar(BucketSize::Hour, day, day, (date(2026, 12, 1), 0), "Europe/London");
        assert_eq!(hours.spans.len(), 25);
        assert_eq!(hours.spans[0].title(), "Sun 25 Oct 2026, 00:00 to 01:00");
        assert_eq!(hours.spans[1].title(), "Sun 25 Oct 2026, 01:00 to 02:00 BST");
        assert_eq!(hours.spans[2].title(), "Sun 25 Oct 2026, 01:00 to 02:00 GMT");
        assert_eq!(hours.words(&hours.spans[24]), "Sunday 25 October, 23:00 to 00:00");
        assert_eq!(hours.spans[1].hour.as_ref().unwrap().hour, 1.try_into().unwrap());
    }

    #[test]
    fn a_day_of_23_hours_leaves_out_the_one_that_is_skipped() {
        let day = date(2026, 3, 29);
        let hours = calendar(BucketSize::Hour, day, day, (day, 12), "Europe/London");
        assert_eq!(hours.spans.len(), 23);
        assert_eq!(hours.spans[1].title(), "Sun 29 Mar 2026, 02:00 to 03:00");
        assert_eq!(
            labels(&hours, 27.0),
            ["29 Mar", "03:00", "06:00", "09:00", "12:00", "15:00", "18:00", "21:00"]
        );
    }

    #[test]
    fn only_what_includes_now_is_running() {
        let day = date(2026, 12, 29);
        let hours = calendar(BucketSize::Hour, day, day, (day, 16), "Europe/London");
        let phases: Vec<_> = hours.spans.iter().map(|span| span.phase).collect();
        assert_eq!(phases[15..18], [Phase::Over, Phase::Running, Phase::ToCome]);
        assert_eq!(hours.latest(), Some(16));

        let past = calendar(
            BucketSize::Day,
            date(2026, 12, 1),
            date(2026, 12, 3),
            (day, 0),
            "Europe/London",
        );
        assert!(past.spans.iter().all(|span| span.phase == Phase::Over));
        assert_eq!(past.latest(), Some(2));
    }

    #[test]
    fn too_many_bars_become_larger_ones() {
        let last = date(2026, 12, 29);
        let days = |first| calendar(BucketSize::Day, first, last, (last, 16), "Europe/London");
        assert_eq!(days(date(2026, 9, 1)).step, Step::Days);

        let year = days(date(2026, 1, 1));
        assert_eq!((year.step, year.spans.len()), (Step::Weeks(1), 53));
        assert_eq!(year.spans[0].title(), "1 to 4 Jan 2026");
        assert_eq!(year.spans[0].buckets, 0..4);
        assert_eq!(year.spans[1].buckets, 4..11);

        let five_years = days(date(2022, 1, 1));
        assert_eq!((five_years.step, five_years.spans.len()), (Step::Months(1), 60));
        let long = calendar(BucketSize::Month, date(1970, 1, 1), last, (last, 16), "UTC");
        assert_eq!((long.step, long.spans.len()), (Step::Years(1), 57));
        assert_eq!(long.spans[0].title(), "1970");
        assert_eq!(long.spans[56].title(), "1 Jan to 29 Dec 2026");
        assert_eq!(labels(&long, 12.0)[..3], ["1970", "1975", "1980"]);
        assert_eq!(labels(&long, 3.0), ["1980", "2000", "2020"]);
    }

    #[test]
    fn dates_are_below_mondays_or_every_day() {
        let days = thirty_days();
        let weekly = ["30 Nov", "7 Dec", "14 Dec", "21 Dec", "28 Dec"];
        assert_eq!(labels(&days, 36.8), weekly);
        assert_eq!(labels(&days, 15.9), weekly);
        assert_eq!(labels(&days, 60.0).len(), 30);
        assert_eq!(labels(&days, 5.0), ["7 Dec", "21 Dec"]);
        assert_eq!(labels(&days, 3.0), ["1 Dec"]);
    }

    #[test]
    fn a_day_is_named_at_midnight_and_hours_are_round() {
        let (first, last) = (date(2026, 12, 28), date(2026, 12, 29));
        let hours = calendar(BucketSize::Hour, first, last, (last, 16), "Europe/London");
        assert_eq!(
            labels(&hours, 23.0),
            [
                "28 Dec", "03:00", "06:00", "09:00", "12:00", "15:00", "18:00", "21:00", "29 Dec", "03:00", "06:00",
                "09:00", "12:00", "15:00", "18:00", "21:00"
            ]
        );
        assert_eq!(labels(&hours, 5.0), ["28 Dec", "12:00", "29 Dec", "12:00"]);
    }

    #[test]
    fn every_midnight_has_its_date_between_the_hours() {
        let mut first = date(2026, 1, 1);
        while first.year() == 2026 {
            let last = first.tomorrow().unwrap();
            let hours = calendar(BucketSize::Hour, first, last, (last, 16), "UTC");
            let day = |date: Date| date.strftime("%-d %b").to_string();
            assert_eq!(
                labels(&hours, 5.0),
                [day(first), "12:00".to_owned(), day(last), "12:00".to_owned()]
            );
            first = last;
        }
    }

    #[test]
    fn months_are_counted_from_january_in_every_year() {
        let last = date(2028, 12, 29);
        let months = calendar(BucketSize::Month, date(2027, 1, 1), last, (last, 16), "UTC");
        assert_eq!(labels(&months, 11.0), ["2027", "Jul", "2028", "Jul"]);
    }

    #[test]
    fn months_have_the_year_in_january() {
        let last = date(2026, 12, 29);
        let months = calendar(BucketSize::Month, date(2024, 11, 1), last, (last, 16), "UTC");
        assert_eq!(labels(&months, 60.0)[..4], ["Nov", "Dec", "2025", "Feb"]);
        assert_eq!(labels(&months, 11.0), ["2025", "Jul", "2026", "Jul"]);
        let weeks = calendar(BucketSize::Week, date(2026, 6, 10), last, (last, 16), "UTC");
        assert_eq!(labels(&weeks, 37.0)[..3], ["22 Jun", "6 Jul", "20 Jul"]);
        assert_eq!(labels(&weeks, 13.0), ["Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]);
    }

    #[test]
    fn a_few_days_without_a_monday_still_have_a_date() {
        let last = date(2026, 12, 27);
        let days = calendar(BucketSize::Day, date(2026, 12, 22), last, (last, 1), "UTC");
        assert_eq!(labels(&days, 20.0), ["22 Dec"]);
    }

    #[test]
    fn without_a_period_there_are_no_bars() {
        let calendar = Calendar::new(BucketSize::Day, &[], None, 0, &TimeZone::UTC);
        assert_eq!(calendar.spans, []);
        assert_eq!(calendar.latest(), None);
        assert_eq!(calendar.period(), None);
        assert_eq!(ticks(&calendar, 10.0, 52.0), []);
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn every_bucket_is_in_exactly_one_bar(days in 1_i64..2500, before in 0_i64..4000, size in 1_usize..4) {
            let last = date(2027, 3, 1).checked_sub(before.days()).unwrap();
            let first = last.checked_sub((days - 1).days()).unwrap();
            let size = [BucketSize::Hour, BucketSize::Day, BucketSize::Week, BucketSize::Month][size];
            let zone = zone("Europe/London");
            let period = Period { first, last };
            let starts = starts(size, period, &zone);
            let calendar = Calendar::new(size, &starts, Some(period), 0, &zone);

            prop_assert!(calendar.spans.len() <= MOST_BARS);
            let mut next = (0, first);
            for span in &calendar.spans {
                prop_assert_eq!(span.buckets.start, next.0);
                prop_assert_eq!(span.dates.first, next.1);
                prop_assert_eq!(span.starts_at, starts[span.buckets.start]);
                next = (span.buckets.end, span.dates.last.tomorrow().unwrap());
            }
            prop_assert_eq!(next, (starts.len(), last.tomorrow().unwrap()));
        }

        #[test]
        fn dates_never_touch_and_there_is_always_one(days in 1_i64..800, distance in 1.0_f32..80.0) {
            let last = date(2026, 12, 29);
            let first = last.checked_sub((days - 1).days()).unwrap();
            let calendar = calendar(BucketSize::Day, first, last, (last, 1), "Europe/London");
            let ticks = ticks(&calendar, distance, 52.0);
            prop_assert!(!ticks.is_empty());
            for pair in ticks.windows(2) {
                prop_assert!((pair[1].bar - pair[0].bar) as f32 * distance >= 52.0);
            }
        }
    }
}
