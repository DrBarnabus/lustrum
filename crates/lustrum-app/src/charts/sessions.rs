use std::cmp::Reverse;

use lustrum_format::exact_count;
use lustrum_model::{Filter, Overview, OverviewRequest};

use super::{
    UnknownTimeZone,
    bands::Bands,
    calendar::{Calendar, Phase, ticks},
    details::Details,
    if_within,
    picture::{Canvas, Grid, Picture, Place, round_at_top},
    scale::Scale,
    view::{Direction, Figure},
    zone_of,
};
use crate::data::Slice;

const TOP: f32 = 3.0;
const FOOT: f32 = 131.0;
const HEIGHT: f32 = 151.0;
const DATES_TOP: f32 = 136.0;
const LEFT: f32 = 20.0;
const SHARE_OF_BAR: f32 = 0.7;
const WIDEST_BAR: f32 = 40.0;
const RADIUS: f32 = 3.0;
const DISTANCE_OF_DATES: f32 = 52.0;

#[derive(Debug, Clone)]
pub struct SessionsAtOnce {
    filter: Filter,
    calendar: Calendar,
    peaks: Vec<u64>,
    scale: Scale,
}

impl SessionsAtOnce {
    pub fn new(request: &OverviewRequest, overview: &Overview) -> Result<Self, UnknownTimeZone> {
        let sessions = &overview.concurrent_sessions;
        let starts: Vec<_> = sessions.peaks.iter().map(|peak| peak.starts_at).collect();
        let calendar = Calendar::new(
            sessions.bucket_size,
            &starts,
            overview.period,
            request.now,
            &zone_of(&request.filter)?,
        );
        let peaks = calendar.spans.iter().map(|span| {
            let peaks = sessions.peaks.get(span.buckets.clone()).unwrap_or_default();
            peaks.iter().map(|peak| peak.sessions).max().unwrap_or(0)
        });
        let peaks: Vec<_> = peaks.collect();
        Ok(Self {
            filter: request.filter.clone(),
            scale: Scale::of_counts(peaks.iter().max().copied().unwrap_or(0)),
            calendar,
            peaks,
        })
    }

    pub fn title(&self) -> String {
        format!("Most sessions at once, per {}", self.calendar.step.unit())
    }

    fn slice(&self, bar: usize) -> Slice {
        let span = self.calendar.spans.get(bar);
        let hour = span.and_then(|span| span.hour.as_ref());
        Slice {
            dates: span.map(|span| span.dates),
            hours: hour.map(|hour| hour.hour).into_iter().collect(),
            ..Slice::default()
        }
    }
}

impl Figure for SessionsAtOnce {
    type Mark = usize;
    type Click = Slice;

    const HEIGHT: f32 = HEIGHT;
    const LEAST_WIDTH: f32 = 180.0;

    fn chart_id(&self) -> &'static str {
        "sessions-at-once"
    }

    fn summary(&self) -> String {
        let title = self.title();
        let Some(period) = self.calendar.period() else {
            return format!("{title}. Nothing was recorded");
        };
        let bars = self.peaks.iter().zip(&self.calendar.spans).enumerate();
        let highest = bars.max_by_key(|(place, (peak, _))| (**peak, Reverse(*place)));
        let highest = highest.filter(|(_, (peak, _))| **peak > 0).map_or_else(
            || "There were none".to_owned(),
            |(_, (peak, span))| format!("The highest is {}, {}", exact_count(*peak), self.calendar.words(span)),
        );
        format!("{title}, {period}. {highest}")
    }

    fn picture(&self, canvas: &Canvas) -> Picture<usize> {
        let numbers: Vec<_> = self
            .scale
            .amounts()
            .map(|number| (self.scale.share(number), exact_count(number)))
            .collect();
        let grid = Grid::new(canvas, LEFT, TOP..FOOT, &numbers);
        let mut picture = Picture {
            shapes: grid.shapes,
            places: Vec::new(),
        };
        let room = canvas.physical(grid.left)..canvas.physical_width();
        let bands = Bands::new(room, self.peaks.len(), SHARE_OF_BAR, canvas.physical(WIDEST_BAR));
        let foot = canvas.physical(FOOT);
        for (bar, peak) in self.peaks.iter().enumerate() {
            let height = f64::from(foot - canvas.physical(TOP)) * self.scale.share(*peak);
            let height = (height.round() as i32).max(i32::from(*peak > 0));
            let area = canvas.area(bands.bar(bar), foot - height..foot);
            if *peak > 0 {
                let radius = RADIUS.min((area.x.end - area.x.start) / 4.0);
                let shape = area.filled(canvas.colours.slate, round_at_top(radius));
                picture.shapes.push(shape);
            }
            picture.places.push(Place {
                mark: bar,
                reach: canvas.area(bands.slot(bar), 0..canvas.physical(HEIGHT)),
                area,
            });
        }
        let distance = bands.distance() / canvas.scale_factor;
        let dates = ticks(&self.calendar, distance, DISTANCE_OF_DATES).into_iter();
        picture.shapes.extend(
            dates.map(|tick| canvas.text_below(tick.label, bands.middle(tick.bar) / canvas.scale_factor, DATES_TOP)),
        );
        picture
    }

    fn first_stop(&self) -> Option<usize> {
        self.calendar.latest()
    }

    fn next(&self, bar: usize, direction: Direction) -> Option<usize> {
        let last = self.peaks.len().checked_sub(1)?;
        match direction {
            Direction::Before => bar.checked_sub(1),
            Direction::After => Some(bar + 1).filter(|bar| *bar <= last),
            Direction::First => Some(0),
            Direction::Last => Some(last),
            Direction::Above | Direction::Below => None,
        }
    }

    fn same(&self, earlier: &Self, bar: usize) -> Option<usize> {
        self.calendar.find(earlier.calendar.spans.get(bar)?.starts_at)
    }

    fn name(&self, bar: usize) -> String {
        let Some((peak, span)) = self.peaks.get(bar).zip(self.calendar.spans.get(bar)) else {
            return String::new();
        };
        let date = self.calendar.words(span);
        match span.phase {
            Phase::Over => format!("{date}, {}", at_once(*peak)),
            Phase::Running => format!("{date} so far, {}", at_once(*peak)),
            Phase::ToCome => format!("{date}, still to come"),
        }
    }

    fn details(&self, bar: usize) -> Details {
        let Some((peak, span)) = self.peaks.get(bar).zip(self.calendar.spans.get(bar)) else {
            return Details::default();
        };
        let title = span.title();
        let (title, note) = match span.phase {
            Phase::Over => (title, at_once(*peak)),
            Phase::Running => (format!("{title}, so far"), at_once(*peak)),
            Phase::ToCome => (title, "still to come".to_owned()),
        };
        let mut letters = note.chars();
        let first = letters.next().map(|first| first.to_ascii_uppercase());
        Details {
            title,
            note: Some(first.into_iter().chain(letters).collect()),
            ..Details::default()
        }
    }

    fn id(&self, bar: usize) -> String {
        self.calendar
            .spans
            .get(bar)
            .map_or(0, |span| span.starts_at)
            .to_string()
    }

    fn click(&self, bar: usize) -> Option<Slice> {
        if_within(&self.filter, self.slice(bar))
    }
}

fn at_once(sessions: u64) -> String {
    match sessions {
        0 => "no sessions".to_owned(),
        1 => "1 session".to_owned(),
        sessions => format!("{} sessions at once", exact_count(sessions)),
    }
}

#[cfg(test)]
mod tests {
    use jiff::{ToSpan, civil::Date, tz::TimeZone};
    use lustrum_model::{BucketSize, ConcurrentSessions, Period, SessionPeak, Timestamp};
    use proptest::prelude::*;

    use super::{
        super::{
            picture::testing::{canvas, texts},
            testing::{overview, request},
        },
        *,
    };
    use crate::ui::{LIGHT, drawing::Shape};

    const LAST: Date = Date::constant(2026, 12, 29);

    fn at(date: Date, hour: i8) -> Timestamp {
        TimeZone::UTC
            .to_timestamp(date.at(hour, 0, 0, 0))
            .unwrap()
            .as_millisecond()
    }

    fn days(peaks: &[u64]) -> SessionsAtOnce {
        let first = LAST.checked_sub((peaks.len() as i64 - 1).days()).unwrap();
        let peaks = peaks.iter().zip(0_i64..).map(|(sessions, day)| SessionPeak {
            starts_at: at(first.checked_add(day.days()).unwrap(), 0),
            sessions: *sessions,
        });
        let sessions = ConcurrentSessions {
            bucket_size: BucketSize::Day,
            peaks: peaks.collect(),
        };
        let overview = Overview {
            period: Some(Period { first, last: LAST }),
            concurrent_sessions: sessions,
            ..overview()
        };
        SessionsAtOnce::new(&request(at(LAST, 16)), &overview).unwrap()
    }

    #[test]
    fn bars_are_as_high_as_their_numbers() {
        let figure = days(&[
            4, 5, 3, 5, 3, 1, 2, 4, 6, 5, 4, 3, 0, 2, 5, 5, 6, 5, 3, 1, 1, 5, 6, 7, 3, 0, 1, 2, 5, 5,
        ]);
        let picture = figure.picture(&canvas(496.0, 1.0));
        assert_eq!(
            texts(&picture),
            ["0", "4", "8", "30 Nov", "7 Dec", "14 Dec", "21 Dec", "28 Dec"]
        );
        let first = &picture.places[0].area;
        assert_eq!((first.x.clone(), first.y.clone()), (22.0..33.0, 67.0..131.0));
        assert_eq!(
            figure.summary(),
            "Most sessions at once, per day, 30 November to 29 December 2026. The highest is 7, Wednesday 23 December"
        );
    }

    #[test]
    fn a_bar_is_named_in_words_and_leads_to_its_day() {
        let figure = days(&[1200, 0, 1]);
        assert_eq!(figure.name(0), "Sunday 27 December, 1,200 sessions at once");
        assert_eq!(figure.name(1), "Monday 28 December, no sessions");
        assert_eq!(figure.name(2), "Tuesday 29 December so far, 1 session");
        let details = figure.details(1);
        assert_eq!(
            (details.title.as_str(), details.note.as_deref()),
            ("Mon 28 Dec 2026", Some("No sessions"))
        );
        assert_eq!(
            figure.slice(2).dates,
            Some(Period {
                first: LAST,
                last: LAST
            })
        );
    }

    #[test]
    fn a_year_of_days_shows_the_highest_of_each_week() {
        let mut peaks = vec![1; 365];
        peaks[364] = 9;
        let figure = days(&peaks);
        assert_eq!(figure.title(), "Most sessions at once, per week");
        assert_eq!(figure.peaks.len(), 53);
        assert_eq!((figure.peaks[51], figure.peaks[52]), (1, 9));
        assert_eq!(figure.details(52).title, "28 to 29 Dec 2026, so far");
        let week = Slice {
            dates: Some(Period {
                first: Date::constant(2026, 12, 28),
                last: LAST,
            }),
            ..Slice::default()
        };
        assert_eq!(figure.slice(52), week);
    }

    #[test]
    fn a_bar_of_an_hour_leads_to_that_hour_of_its_day() {
        let peaks = (0..24).map(|hour| SessionPeak {
            starts_at: at(LAST, hour),
            sessions: 1,
        });
        let period = Period {
            first: LAST,
            last: LAST,
        };
        let overview = Overview {
            period: Some(period),
            concurrent_sessions: ConcurrentSessions {
                bucket_size: BucketSize::Hour,
                peaks: peaks.collect(),
            },
            ..overview()
        };
        let figure = SessionsAtOnce::new(&request(at(LAST, 16)), &overview).unwrap();
        let hour = Slice {
            dates: Some(period),
            hours: vec![9.try_into().unwrap()],
            ..Slice::default()
        };
        assert_eq!(figure.slice(9), hour);
    }

    #[test]
    fn only_bars_with_sessions_are_drawn_and_their_tops_are_round() {
        let radii = |figure: SessionsAtOnce, width| {
            let shapes = figure.picture(&canvas(width, 1.0)).shapes.into_iter();
            let bars = shapes.filter_map(|shape| match shape {
                Shape::Box { colour, corners, .. } if colour == LIGHT.slate => {
                    Some((corners.top_left, corners.top_right, corners.bottom_left))
                }
                _ => None,
            });
            bars.collect::<Vec<_>>()
        };
        assert_eq!(radii(days(&[2, 0, 1]), 496.0), [(3.0, 3.0, 0.0); 2]);
        assert_eq!(radii(days(&[1; 90]), 560.0), [(1.0, 1.0, 0.0); 90]);
    }

    #[test]
    fn a_bar_keeps_its_id_when_only_its_number_changes() {
        let (before, after) = (days(&[1, 2]), days(&[3, 4]));
        assert_eq!(before.id(0), after.id(0));
        assert_ne!(before.id(0), before.id(1));
    }

    #[test]
    fn without_sessions_there_is_only_an_axis() {
        assert_eq!(texts(&days(&[0]).picture(&canvas(496.0, 1.0))), ["0", "29 Dec"]);
        assert!(days(&[0]).summary().ends_with("There were none"));
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn every_bar_with_sessions_can_be_seen(
            peaks in prop::collection::vec(prop_oneof![Just(0_u64), 0_u64..100_000], 1..2000), width in 180.0_f32..1500.0, scale_factor in 1.0_f32..3.0
        ) {
            let figure = days(&peaks);
            prop_assert_eq!(figure.peaks.iter().max(), peaks.iter().max());
            for place in figure.picture(&canvas(width, scale_factor)).places {
                let height = (place.area.y.end - place.area.y.start) * scale_factor;
                prop_assert_eq!(height > 0.9, figure.peaks[place.mark] > 0);
            }
        }
    }
}
