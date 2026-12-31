use std::cmp::Reverse;

use gpui_kit::Corners;
use lustrum_format::{counted, exact_count, one_line, sentence};
use lustrum_model::{Filter, Timestamp};

use super::{
    UnknownTimeZone,
    bands::Bands,
    calendar::{Calendar, Phase},
    details::Details,
    picture::{Canvas, Grid, Picture, Place, round_at_top},
    scale::Scale,
    stack::stack,
    trend::{self, LeadsTo, Margins, TimeFrame},
    view::{Direction, Figure},
};
use crate::data::Slice;

const SHARE_OF_BAR: f32 = 0.62;
const WIDEST_BAR: f32 = 40.0;
const RADIUS: f32 = 3.0;
const LOWEST_PART: f32 = 2.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Calls {
    pub all: u64,
    pub failed: u64,
}

/// How often a tool was called in each bucket, with those that failed at the foot of the bars.
#[derive(Debug, Clone)]
pub struct CallsOverTime {
    name: String,
    filter: Filter,
    calendar: Calendar,
    /// One for each bar of the calendar.
    calls: Vec<Calls>,
    scale: Scale,
}

impl CallsOverTime {
    /// `name` is that of the tool, or of what it was called with.
    pub fn new(
        name: &str,
        frame: &TimeFrame,
        calls: impl IntoIterator<Item = (Timestamp, Calls)>,
    ) -> Result<Self, UnknownTimeZone> {
        let (starts, buckets): (Vec<_>, Vec<_>) = calls.into_iter().unzip();
        let calendar = frame.calendar(&starts)?;
        let in_bar = calendar.spans.iter().map(|span| {
            let buckets = buckets.get(span.buckets.clone()).unwrap_or_default();
            buckets.iter().fold(Calls::default(), |sum, calls: &Calls| Calls {
                all: sum.all.saturating_add(calls.all),
                failed: sum.failed.saturating_add(calls.failed),
            })
        });
        let calls: Vec<_> = in_bar.collect();
        Ok(Self {
            name: one_line(name).into_owned(),
            filter: frame.filter.clone(),
            scale: Scale::of_counts(calls.iter().map(|calls| calls.all).max().unwrap_or(0)),
            calendar,
            calls,
        })
    }

    /// What one bar is of, such as a day.
    pub fn unit(&self) -> &'static str {
        self.calendar.step.unit()
    }

    fn draw_bar(&self, bar: usize, calls: Calls, bands: &Bands, canvas: &Canvas, picture: &mut Picture<usize>) {
        let (top, foot) = (
            canvas.physical(Margins::OF_TOOLS.top),
            canvas.physical(Margins::OF_TOOLS.foot(canvas)),
        );
        let succeeded = calls.all.saturating_sub(calls.failed);
        let parts = [
            (calls.failed, canvas.colours.failure_mark),
            (succeeded, canvas.colours.slate),
        ];
        let parts: Vec<_> = parts.into_iter().filter(|(calls, _)| *calls > 0).collect();
        let height = (f64::from(foot - top) * self.scale.share(calls.all)).round() as i32;
        let least = canvas.physical(LOWEST_PART);
        let amounts: Vec<_> = parts.iter().map(|(calls, _)| *calls).collect();
        let heights = stack(&amounts, height.max(least * parts.len() as i32), 0, least);
        for (part, (up, (_, colour))) in heights.iter().zip(&parts).enumerate() {
            let area = canvas.area(bands.bar(bar), foot - up.end..foot - up.start);
            let corners = if part + 1 == parts.len() {
                round_at_top(area.radius_that_fits(RADIUS))
            } else {
                Corners::default()
            };
            picture.shapes.push(area.filled(*colour, corners));
        }
        let height = heights.last().map_or(0, |top| top.end);
        picture.places.push(Place {
            mark: bar,
            reach: canvas.area(bands.slot(bar), 0..canvas.physical(canvas.height)),
            area: canvas.area(bands.bar(bar), foot - height..foot),
        });
    }
}

fn words(calls: Calls) -> String {
    match calls {
        Calls { all: 0, .. } => "no calls".to_owned(),
        Calls { all, failed: 0 } => counted(all, "call"),
        Calls { all, failed } => format!("{}, {} failed", counted(all, "call"), exact_count(failed)),
    }
}

impl Figure for CallsOverTime {
    type Mark = usize;
    type Click = Slice;

    const HEIGHT: f32 = trend::HEIGHT;
    const LEAST_WIDTH: f32 = trend::LEAST_WIDTH;

    fn chart_id(&self) -> &'static str {
        "calls-over-time"
    }

    fn summary(&self) -> String {
        let title = format!("Calls of {} per {}", self.name, self.unit());
        let Some(period) = self.calendar.period() else {
            return format!("{title}. Nothing was recorded");
        };
        let bars = self.calls.iter().zip(&self.calendar.spans).enumerate();
        let most = bars.max_by_key(|(bar, (calls, _))| (calls.all, Reverse(*bar)));
        let most = most.filter(|(_, (calls, _))| calls.all > 0).map_or_else(
            || "There were none".to_owned(),
            |(_, (calls, span))| {
                let so_far = if span.phase == Phase::Running { " so far" } else { "" };
                let failed = match calls.failed {
                    0 => String::new(),
                    failed => format!("{} of them failed, ", exact_count(failed)),
                };
                format!(
                    "The most were {}, {failed}{}{so_far}",
                    exact_count(calls.all),
                    self.calendar.words(span)
                )
            },
        );
        format!("{title}, {period}. {most}")
    }

    fn picture(&self, canvas: &Canvas) -> Picture<usize> {
        let numbers = self.scale.amounts();
        let numbers: Vec<_> = numbers
            .map(|number| (self.scale.share(number), exact_count(number)))
            .collect();
        let Margins { left, top, .. } = Margins::OF_TOOLS;
        let grid = Grid::new(canvas, left, top..Margins::OF_TOOLS.foot(canvas), &numbers);
        let mut picture = Picture {
            shapes: grid.shapes,
            ..Picture::default()
        };
        let room = canvas.physical(grid.left)..canvas.physical_width();
        let bands = Bands::new(room, self.calls.len(), SHARE_OF_BAR, canvas.physical(WIDEST_BAR));
        for (bar, calls) in self.calls.iter().enumerate() {
            self.draw_bar(bar, *calls, &bands, canvas, &mut picture);
        }
        picture.shapes.extend(trend::dates(&self.calendar, &bands, canvas));
        picture
    }

    fn first_stop(&self) -> Option<usize> {
        self.calendar.latest()
    }

    fn next(&self, bar: usize, direction: Direction) -> Option<usize> {
        self.calendar.next(bar, direction)
    }

    fn same(&self, earlier: &Self, bar: usize) -> Option<usize> {
        self.calendar.same(&earlier.calendar, bar)
    }

    fn stop_after(&self, earlier: &Self, bar: usize) -> Option<usize> {
        let has_calls = |bar: usize| self.calls.get(bar).is_some_and(|calls| calls.all > 0);
        trend::stop_after(&self.calendar, &earlier.calendar, bar, has_calls)
    }

    fn name(&self, bar: usize) -> String {
        let calls = self.calls.get(bar).copied().unwrap_or_default();
        trend::name(&self.calendar, bar, &words(calls))
    }

    fn details(&self, bar: usize) -> Details {
        let calls = self.calls.get(bar).copied().unwrap_or_default();
        let leads_to = self.click(bar).map(|_| LeadsTo::ItsTime);
        trend::details(&self.calendar, bar, vec![sentence(&words(calls))], leads_to)
    }

    fn id(&self, bar: usize) -> String {
        self.calendar.id(bar)
    }

    fn click(&self, bar: usize) -> Option<Slice> {
        self.calls.get(bar).filter(|calls| calls.all > 0)?;
        LeadsTo::ItsTime.click(self.calendar.slice(bar), &self.filter)
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::Period;
    use proptest::prelude::*;

    use super::{
        super::{
            picture::testing::{canvas, texts},
            testing::days,
        },
        *,
    };
    use crate::ui::{LIGHT, drawing::Shape};

    /// How many calls there were on each day, and how many of them failed.
    fn calls(each: &[(u64, u64)]) -> CallsOverTime {
        let (frame, starts) = days(each.len() as i64);
        let calls = each.iter().map(|&(all, failed)| Calls { all, failed });
        CallsOverTime::new("Bash", &frame, starts.zip(calls)).unwrap()
    }

    fn canvas_of_tools(width: f32, scale_factor: f32) -> Canvas<'static> {
        Canvas {
            height: 132.0,
            ..canvas(width, scale_factor)
        }
    }

    /// The left edge, the top and the foot of each part of a bar in the colour.
    fn parts(picture: &Picture<usize>, wanted: gpui_kit::Hsla) -> Vec<(f32, f32, f32)> {
        let parts = picture.shapes.iter().filter_map(|shape| match shape {
            Shape::Box { x, y, colour, .. } if *colour == wanted => Some((x.start, y.start, y.end)),
            _ => None,
        });
        parts.collect()
    }

    #[test]
    fn failures_are_at_the_foot_of_the_bars() {
        let mut each = [(0, 0); 30];
        each[22] = (341, 12);
        each[5] = (12, 0);
        each[29] = (230, 3);
        let figure = calls(&each);
        let picture = figure.picture(&canvas_of_tools(547.0, 1.0));
        assert_eq!(
            texts(&picture),
            ["0", "200", "400", "30 Nov", "7 Dec", "14 Dec", "21 Dec", "28 Dec"]
        );
        let failed = parts(&picture, LIGHT.failure_mark);
        assert_eq!(failed, [(413.0, 111.0, 114.0), (533.0, 112.0, 114.0)]);
        let others = parts(&picture, LIGHT.slate);
        assert_eq!(
            others,
            [(123.0, 111.0, 114.0), (413.0, 22.0, 111.0), (533.0, 52.0, 112.0)]
        );
        assert_eq!(
            figure.summary(),
            "Calls of Bash per day, 30 November to 29 December 2026. The most were 341, 12 of them failed, \
             Tuesday 22 December"
        );
    }

    #[test]
    fn a_bar_is_round_at_its_top_alone_and_found_where_it_is_drawn() {
        let picture = calls(&[(300, 100), (200, 0), (100, 100)]).picture(&canvas_of_tools(340.0, 1.0));
        let radii = picture.shapes.iter().filter_map(|shape| match shape {
            Shape::Box { colour, corners, .. } if [LIGHT.failure_mark, LIGHT.slate].contains(colour) => {
                Some((corners.top_left, corners.top_right, corners.bottom_left))
            }
            _ => None,
        });
        let round = (RADIUS, RADIUS, 0.0);
        assert_eq!(radii.collect::<Vec<_>>(), [(0.0, 0.0, 0.0), round, round, round]);

        let places: Vec<_> = picture.places.iter().map(|place| place.area.y.clone()).collect();
        let (failed, others) = (parts(&picture, LIGHT.failure_mark), parts(&picture, LIGHT.slate));
        assert_eq!(
            places,
            [
                others[0].1..failed[0].2,
                others[1].1..others[1].2,
                failed[1].1..failed[1].2
            ]
        );
    }

    #[test]
    fn a_failure_can_be_seen_in_a_very_low_bar_too() {
        let picture = calls(&[(100_000, 0), (2, 1)]).picture(&canvas_of_tools(340.0, 2.0));
        let heights = [LIGHT.failure_mark, LIGHT.slate].map(|colour| {
            let parts = parts(&picture, colour);
            parts.last().map(|(_, top, foot)| foot - top)
        });
        assert_eq!(heights, [Some(LOWEST_PART); 2]);
    }

    #[test]
    fn the_arrows_go_from_day_to_day_and_a_day_stays_the_same_when_others_come_and_go() {
        let (before, after) = (calls(&[(5, 0); 30]), calls(&[(7, 1); 7]));
        let going = [Direction::Before, Direction::After, Direction::First, Direction::Last];
        assert_eq!(
            going.map(|direction| after.next(3, direction)),
            [Some(2), Some(4), Some(0), Some(6)]
        );
        assert_eq!(
            (after.next(0, Direction::Before), after.next(6, Direction::After)),
            (None, None)
        );

        assert_eq!((after.same(&before, 25), after.same(&before, 5)), (Some(2), None));
        assert_eq!(after.id(2), before.id(25));
        assert_ne!(after.id(2), after.id(3));
    }

    #[test]
    fn a_day_says_its_calls_and_leads_to_itself() {
        let figure = calls(&[(1200, 0), (0, 0), (1, 1)]);
        assert_eq!(figure.name(0), "Sunday 27 December, 1,200 calls");
        assert_eq!(figure.name(1), "Monday 28 December, no calls");
        assert_eq!(figure.name(2), "Tuesday 29 December so far, 1 call, 1 failed");
        let details = figure.details(2);
        assert_eq!(details.title, "Tue 29 Dec 2026, so far");
        assert!(details.is_title_strong);
        assert_eq!(details.lines, ["1 call, 1 failed"]);
        assert_eq!(details.note.as_deref(), Some("Click for this day alone"));

        let today = Period {
            first: jiff::civil::Date::constant(2026, 12, 29),
            last: jiff::civil::Date::constant(2026, 12, 29),
        };
        assert_eq!(figure.click(2).unwrap().dates, Some(today));
        assert_eq!((figure.click(1), figure.details(1).note), (None, None));
        let alone = CallsOverTime {
            filter: figure.click(2).unwrap().within(&figure.filter).unwrap(),
            ..figure
        };
        assert_eq!(alone.click(2), None);
    }

    #[test]
    fn without_calls_only_the_axis_is_there() {
        let nothing = calls(&[]);
        assert_eq!(texts(&nothing.picture(&canvas_of_tools(547.0, 1.0))), ["0"]);
        assert_eq!(nothing.first_stop(), None);
        assert_eq!(nothing.summary(), "Calls of Bash per day. Nothing was recorded");
        let none = calls(&[(0, 0)]);
        assert_eq!(texts(&none.picture(&canvas_of_tools(547.0, 1.0))), ["0", "29 Dec"]);
        assert!(none.summary().ends_with("There were none"));
    }

    #[test]
    fn the_name_of_a_tool_is_on_one_line() {
        let (frame, _) = days(0);
        let figure = CallsOverTime::new("cargo\ntest", &frame, []).unwrap();
        assert_eq!(figure.summary(), "Calls of cargo test per day. Nothing was recorded");
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn every_failure_can_be_seen_and_no_part_leaves_its_bar(
            each in prop::collection::vec((0_u64..100_000, 0_u64..100_000).prop_map(|(one, other)| (one.max(other), one.min(other))), 1..=120),
            width in trend::LEAST_WIDTH..1500.0,
            scale_factor in 1.0_f32..3.0,
        ) {
            let figure = calls(&each);
            let picture = figure.picture(&canvas_of_tools(width, scale_factor));
            let failed = parts(&picture, LIGHT.failure_mark);
            prop_assert_eq!(failed.len(), each.iter().filter(|(_, failed)| *failed > 0).count());
            let others = parts(&picture, LIGHT.slate);
            prop_assert_eq!(others.len(), each.iter().filter(|(all, failed)| all > failed).count());
            for (_, top, foot) in failed.into_iter().chain(others) {
                prop_assert!((foot - top) * scale_factor > 0.99, "{} to {}", top, foot);
                prop_assert!(top >= 5.0 && foot <= 114.5);
            }
            for place in &picture.places {
                prop_assert!(place.area.x.start >= place.reach.x.start && place.area.x.end <= place.reach.x.end);
            }
        }
    }
}
