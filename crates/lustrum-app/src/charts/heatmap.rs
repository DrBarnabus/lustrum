use gpui_kit::Corners;
use lustrum_format::duration;
use lustrum_model::{Filter, Hour, Overview, OverviewRequest, Weekday};

use super::{
    calendar::hours,
    details::Details,
    if_within,
    picture::{Canvas, Picture, Place},
    view::{Direction, Figure},
};
use crate::data::Slice;

const LEFT: f32 = 36.0;
const ROW_DISTANCE: f32 = 19.0;
const HOURS_TOP: f32 = 136.0;
const GAP: f32 = 2.0;
const RADIUS: f32 = 2.0;
const HOURS: usize = 24;
const HOURS_BETWEEN_NAMES: usize = 6;
const SHADES_ABOVE_NONE: u128 = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityByHour {
    filter: Filter,
    active_ms: [[u64; HOURS]; 7],
    most: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    weekday: usize,
    hour: usize,
}

impl ActivityByHour {
    pub fn new(request: &OverviewRequest, overview: &Overview) -> Self {
        let activity = &overview.activity;
        let most = activity.active_ms.iter().flatten().max();
        Self {
            filter: request.filter.clone(),
            active_ms: activity.active_ms,
            most: most.copied().unwrap_or(0),
        }
    }

    pub fn title(&self) -> String {
        "Active time by weekday and hour".to_owned()
    }

    pub fn most(&self) -> Option<String> {
        (self.most > 0).then(|| duration(self.most))
    }

    fn cells(&self) -> impl Iterator<Item = (Cell, u64)> + '_ {
        let rows = self.active_ms.iter().enumerate();
        rows.flat_map(|(weekday, row)| {
            let cells = row.iter().enumerate();
            cells.map(move |(hour, active_ms)| (Cell { weekday, hour }, *active_ms))
        })
    }

    fn shade(&self, active_ms: u64) -> usize {
        let share = (u128::from(active_ms) * SHADES_ABOVE_NONE).div_ceil(u128::from(self.most.max(1)));
        share as usize
    }

    fn active_ms(&self, Cell { weekday, hour }: Cell) -> u64 {
        let row = self.active_ms.get(weekday);
        row.and_then(|row| row.get(hour)).copied().unwrap_or(0)
    }

    fn slice(&self, cell: Cell) -> Slice {
        Slice {
            weekdays: cell.weekday().into_iter().collect(),
            hours: cell.hour().into_iter().collect(),
            ..Slice::default()
        }
    }
}

impl Cell {
    fn weekday(self) -> Option<Weekday> {
        Weekday::ALL.get(self.weekday).copied()
    }

    fn hour(self) -> Option<Hour> {
        u8::try_from(self.hour).ok()?.try_into().ok()
    }

    fn name(self) -> String {
        let weekday = self.weekday().map_or("", weekday_name);
        let hours = self.hour().map(hours).unwrap_or_default();
        format!("{weekday}s, {hours}")
    }
}

fn weekday_name(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "Monday",
        Weekday::Tuesday => "Tuesday",
        Weekday::Wednesday => "Wednesday",
        Weekday::Thursday => "Thursday",
        Weekday::Friday => "Friday",
        Weekday::Saturday => "Saturday",
        Weekday::Sunday => "Sunday",
    }
}

impl Figure for ActivityByHour {
    type Mark = Cell;
    type Click = Slice;

    const HEIGHT: f32 = 151.0;
    const LEAST_WIDTH: f32 = LEFT + 24.0 * 5.0;

    fn chart_id(&self) -> &'static str {
        "activity-by-hour"
    }

    fn summary(&self) -> String {
        let busiest = self.first_stop().filter(|_| self.most > 0);
        let title = self.title();
        busiest.map_or_else(
            || format!("{title}. There was none"),
            |cell| format!("{title}. The most is {}, on {}", duration(self.most), cell.name()),
        )
    }

    fn picture(&self, canvas: &Canvas) -> Picture<Cell> {
        let left = canvas.physical(LEFT);
        let width = canvas.physical_width() - left + canvas.physical(GAP);
        let column = |hour: usize| left + (hour as i64 * i64::from(width) / HOURS as i64) as i32;
        let row = |weekday: usize| canvas.physical(weekday as f32 * ROW_DISTANCE);
        let gap = canvas.physical(GAP);

        let mut picture = Picture::default();
        for (weekday, day) in Weekday::ALL.iter().enumerate() {
            let name: String = weekday_name(*day).chars().take(3).collect();
            let top = weekday as f32 * ROW_DISTANCE + 2.0;
            picture
                .shapes
                .push(canvas.text(name, 0.0, top, canvas.colours.quiet_text));
        }
        for (cell, active_ms) in self.cells() {
            let Cell { weekday, hour } = cell;
            let area = canvas.area(
                column(hour)..column(hour + 1) - gap,
                row(weekday)..row(weekday + 1) - gap,
            );
            let [none, ..] = canvas.colours.heatmap;
            let shade = canvas.colours.heatmap.get(self.shade(active_ms)).copied();
            let shape = area.filled(shade.unwrap_or(none), Corners::all(RADIUS));
            picture.shapes.push(shape);
            picture.places.push(Place {
                mark: cell,
                reach: canvas.area(column(hour)..column(hour + 1), row(weekday)..row(weekday + 1)),
                area,
            });
        }
        for hour in (0..HOURS).step_by(HOURS_BETWEEN_NAMES) {
            let x = column(hour) as f32 / canvas.scale_factor;
            picture
                .shapes
                .push(canvas.text(format!("{hour:02}:00"), x, HOURS_TOP, canvas.colours.quiet_text));
        }
        picture
    }

    fn first_stop(&self) -> Option<Cell> {
        let mut cells = self.cells();
        cells
            .find(|(_, active_ms)| *active_ms == self.most)
            .map(|(cell, _)| cell)
    }

    fn next(&self, Cell { weekday, hour }: Cell, direction: Direction) -> Option<Cell> {
        let cell = match direction {
            Direction::Before => Cell {
                weekday,
                hour: hour.checked_sub(1)?,
            },
            Direction::After => Cell {
                weekday,
                hour: hour + 1,
            },
            Direction::Above => Cell {
                weekday: weekday.checked_sub(1)?,
                hour,
            },
            Direction::Below => Cell {
                weekday: weekday + 1,
                hour,
            },
            Direction::First => Cell { weekday, hour: 0 },
            Direction::Last => Cell {
                weekday,
                hour: HOURS - 1,
            },
        };
        (cell.hour < HOURS && cell.weekday < Weekday::ALL.len()).then_some(cell)
    }

    fn same(&self, _: &Self, cell: Cell) -> Option<Cell> {
        Some(cell)
    }

    fn name(&self, cell: Cell) -> String {
        match self.active_ms(cell) {
            0 => format!("{}, no active time", cell.name()),
            active_ms => format!("{}, {} of active time", cell.name(), duration(active_ms)),
        }
    }

    fn details(&self, cell: Cell) -> Details {
        let active_ms = self.active_ms(cell);
        Details {
            title: cell.name(),
            amount: if active_ms == 0 {
                String::new()
            } else {
                duration(active_ms)
            },
            note: Some(
                if active_ms == 0 {
                    "No active time"
                } else {
                    "Active time"
                }
                .to_owned(),
            ),
            ..Details::default()
        }
    }

    fn id(&self, cell: Cell) -> String {
        cell.name()
    }

    fn click(&self, cell: Cell) -> Option<Slice> {
        if_within(&self.filter, self.slice(cell))
    }
}

#[cfg(test)]
mod tests {
    use lustrum_model::ActivityHeatmap;
    use proptest::prelude::*;

    use super::{
        super::picture::testing::{canvas, texts},
        *,
    };
    use crate::ui::{LIGHT, drawing::Shape};

    const MINUTE: u64 = 60_000;

    use super::super::testing::{overview, request};

    fn activity(cells: &[(usize, usize, u64)]) -> ActivityByHour {
        let mut activity = ActivityHeatmap::default();
        for (weekday, hour, active_ms) in cells {
            activity.active_ms[*weekday][*hour] = *active_ms;
        }
        let overview = Overview { activity, ..overview() };
        ActivityByHour::new(&request(0), &overview)
    }

    #[test]
    fn cells_fill_the_width_beside_the_weekdays() {
        let picture = activity(&[(1, 14, 274 * MINUTE)]).picture(&canvas(610.0, 1.0));
        assert_eq!(picture.places.len(), 7 * 24);
        assert_eq!(
            picture.at(36.0 + 14.0 * 24.0 + 1.0, 20.0),
            Some(Cell { weekday: 1, hour: 14 })
        );
        let place = &picture.places[24 + 14];
        assert_eq!((place.area.x.clone(), place.area.y.clone()), (372.0..394.0, 19.0..36.0));
        assert_eq!(texts(&picture)[..2], ["Mon", "Tue"]);
        assert_eq!(texts(&picture)[7..], ["00:00", "06:00", "12:00", "18:00"]);
        assert_eq!(picture.at(10.0, 20.0), None);
    }

    #[test]
    fn a_little_activity_differs_from_none_and_the_most_is_the_darkest() {
        let figure = activity(&[(0, 0, 1), (0, 1, 100 * MINUTE), (0, 2, 50 * MINUTE)]);
        let shades: Vec<_> = figure.active_ms[0][..4]
            .iter()
            .map(|active_ms| figure.shade(*active_ms))
            .collect();
        assert_eq!(shades, [1, 5, 3, 0]);
    }

    #[test]
    fn without_activity_every_cell_is_empty() {
        let figure = activity(&[]);
        let picture = figure.picture(&canvas(612.0, 1.0));
        let is_empty = |shape: &Shape| match shape {
            Shape::Box { colour, .. } => *colour == LIGHT.heatmap[0],
            _ => true,
        };
        assert!(picture.shapes.iter().all(is_empty));
        assert_eq!(figure.most(), None);
        assert_eq!(figure.summary(), "Active time by weekday and hour. There was none");
    }

    #[test]
    fn a_cell_says_its_weekday_hour_and_time() {
        let figure = activity(&[(1, 14, 274 * MINUTE)]);
        let busiest = figure.first_stop().unwrap();
        assert_eq!(figure.name(busiest), "Tuesdays, 14:00 to 15:00, 4h 34m of active time");
        assert_eq!(
            figure.summary(),
            "Active time by weekday and hour. The most is 4h 34m, on Tuesdays, 14:00 to 15:00"
        );
        let details = figure.details(busiest);
        assert_eq!(
            (details.title.as_str(), details.amount.as_str()),
            ("Tuesdays, 14:00 to 15:00", "4h 34m")
        );
        assert_eq!(details.note.as_deref(), Some("Active time"));
        assert_eq!(figure.most().as_deref(), Some("4h 34m"));

        let empty = Cell { weekday: 6, hour: 23 };
        assert_eq!(figure.name(empty), "Sundays, 23:00 to 00:00, no active time");
        let nothing = figure.details(empty);
        assert_eq!(
            (nothing.amount.as_str(), nothing.note.as_deref()),
            ("", Some("No active time"))
        );
        let slice = figure.slice(empty);
        assert_eq!(slice.weekdays, [Weekday::Sunday]);
        assert_eq!(slice.hours, [23.try_into().unwrap()]);
    }

    #[test]
    fn a_cell_keeps_its_id_when_only_its_time_changes() {
        let (before, after) = (activity(&[(1, 14, MINUTE)]), activity(&[(1, 14, 2 * MINUTE)]));
        let (cell, next) = (Cell { weekday: 1, hour: 14 }, Cell { weekday: 1, hour: 15 });
        assert_eq!(before.id(cell), after.id(cell));
        assert_ne!(before.id(cell), before.id(next));
    }

    #[test]
    fn the_arrows_stop_at_the_edges() {
        let figure = activity(&[]);
        let corner = Cell { weekday: 0, hour: 0 };
        assert_eq!(figure.next(corner, Direction::Before), None);
        assert_eq!(figure.next(corner, Direction::Above), None);
        assert_eq!(
            figure.next(corner, Direction::After),
            Some(Cell { weekday: 0, hour: 1 })
        );
        assert_eq!(
            figure.next(corner, Direction::Below),
            Some(Cell { weekday: 1, hour: 0 })
        );
        let last = figure.next(corner, Direction::Last).unwrap();
        assert_eq!(last, Cell { weekday: 0, hour: 23 });
        assert_eq!(figure.next(last, Direction::After), None);
        assert_eq!(figure.next(Cell { weekday: 6, hour: 5 }, Direction::Below), None);
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn every_cell_can_be_seen_and_pointed_at(width in 156.0_f32..2000.0, scale_factor in 1.0_f32..3.0) {
            let picture = activity(&[]).picture(&canvas(width, scale_factor));
            for place in &picture.places {
                prop_assert!(place.area.x.end - place.area.x.start >= 1.0);
                let middle = (place.area.x.start + place.area.x.end) / 2.0;
                prop_assert_eq!(picture.at(middle, place.area.y.start + 5.0), Some(place.mark));
                prop_assert!(place.area.x.end <= width + 1.0);
            }
        }

        #[test]
        fn more_activity_is_never_lighter(one in any::<u64>(), other in any::<u64>()) {
            let figure = activity(&[(0, 0, one), (0, 1, other)]);
            let (less, more) = (one.min(other), one.max(other));
            prop_assert!(figure.shade(less) <= figure.shade(more));
            prop_assert_eq!(figure.shade(less) == 0, less == 0);
            prop_assert!(figure.shade(more) <= 5);
        }
    }
}
