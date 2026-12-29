//! A number that changes at moments and stays the same between them.

use std::ops::Range;

use lustrum_model::Timestamp;

use super::zoom::Scale;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Steps {
    changes: Vec<Timestamp>,
    values: Vec<u64>,
    /// A binary tree of the extremes. Its second half has those of each value, and before it, each has those of its two
    /// children.
    extremes: Vec<Extremes>,
    end: Timestamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extremes {
    pub least: u64,
    pub most: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub pixels: Range<i32>,
    pub values: Extremes,
}

impl Extremes {
    const NONE: Self = Self {
        least: u64::MAX,
        most: 0,
    };

    fn of(value: u64) -> Self {
        Self {
            least: value,
            most: value,
        }
    }

    fn with(self, other: Self) -> Self {
        Self {
            least: self.least.min(other.least),
            most: self.most.max(other.most),
        }
    }
}

impl Steps {
    pub fn new(changes: impl IntoIterator<Item = (Timestamp, u64)>, end: Timestamp) -> Self {
        let mut changes: Vec<_> = changes.into_iter().collect();
        changes.sort_by_key(|(at, _)| *at);
        let (changes, values): (Vec<_>, Vec<_>) = changes.into_iter().unzip();
        let mut levels: Vec<Vec<Extremes>> = Vec::new();
        let mut level: Vec<_> = values.iter().map(|value| Extremes::of(*value)).collect();
        level.resize(level.len().next_power_of_two(), Extremes::NONE);
        while level.len() > 1 {
            let above = level
                .chunks(2)
                .map(|pair| pair.iter().copied().fold(Extremes::NONE, Extremes::with));
            let above = above.collect();
            levels.push(std::mem::replace(&mut level, above));
        }
        levels.push(level);
        let extremes = [vec![Extremes::NONE]].into_iter().chain(levels.into_iter().rev());
        Self {
            end: changes.last().map_or(end, |last| end.max(*last)),
            changes,
            values,
            extremes: extremes.flatten().collect(),
        }
    }

    /// Those that last until the end never stop, or a fall would be drawn there.
    pub fn counting(times: impl IntoIterator<Item = Range<Timestamp>>, within: &Range<Timestamp>) -> Self {
        let times = times.into_iter().filter(|time| !time.is_empty());
        let edges = times.flat_map(|time| [(time.start, 1_i64), (time.end, -1)]);
        let edges = edges.filter(|(at, _)| *at < within.end);
        let mut edges: Vec<_> = edges.chain([(within.start, 0)]).collect();
        edges.sort_unstable_by_key(|(at, _)| *at);
        let mut count = 0;
        let changes = edges.chunk_by(|one, other| one.0 == other.0).filter_map(|edges| {
            count += edges.iter().map(|(_, change)| change).sum::<i64>();
            Some((edges.first()?.0, u64::try_from(count).unwrap_or(0)))
        });
        Self::new(changes.collect::<Vec<_>>(), within.end)
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn most(&self) -> u64 {
        self.extremes(0..self.values.len()).map_or(0, |extremes| extremes.most)
    }

    pub fn at(&self, at: Timestamp) -> Option<u64> {
        let index = self.changes.partition_point(|change| *change <= at);
        self.values.get(index.checked_sub(1)?).copied()
    }

    pub fn next_change(&self, after: Timestamp) -> Option<Timestamp> {
        let next = self.changes.partition_point(|change| *change <= after);
        self.changes.get(next).copied()
    }

    pub fn peak(&self, shown: &Range<Timestamp>) -> Option<(Timestamp, u64)> {
        let first = self.changes.partition_point(|change| *change <= shown.start);
        let end = self.changes.partition_point(|change| *change < shown.end);
        let begins_with = self.at(shown.start).map(|value| (shown.start, value));
        let Some(within) = self.extremes(first..end) else {
            return begins_with;
        };
        if let Some(begins_with) = begins_with.filter(|(_, value)| *value >= within.most) {
            return Some(begins_with);
        }
        let mut range = first..end;
        while range.len() > 1 {
            let middle = usize::midpoint(range.start, range.end);
            let is_before = self
                .extremes(range.start..middle)
                .is_some_and(|before| before.most == within.most);
            range = if is_before {
                range.start..middle
            } else {
                middle..range.end
            };
        }
        Some((*self.changes.get(range.start)?, within.most))
    }

    pub fn stretch_around(&self, at: Timestamp) -> Range<Timestamp> {
        let after = self.changes.partition_point(|change| *change <= at);
        let changes = self.changes.iter().zip(&self.values);
        let start = changes
            .clone()
            .take(after)
            .rev()
            .take_while(|(_, value)| **value > 0)
            .last();
        let end = changes.skip(after).find(|(_, value)| **value == 0);
        start.map_or(at, |(start, _)| *start)..end.map_or(self.end, |(end, _)| *end)
    }

    pub fn columns(&self, scale: &Scale) -> Vec<Column> {
        let mut columns = Vec::new();
        let end = scale.pixel_after(self.end).min(scale.width());
        let mut index = self.changes.partition_point(|change| scale.pixel(*change) < 0);
        let mut value = index.checked_sub(1).and_then(|before| self.values.get(before)).copied();
        let mut pixel = 0;
        while pixel < end {
            let change = self
                .changes
                .get(index)
                .map_or(end, |change| scale.pixel(*change).min(end));
            if change > pixel {
                columns.extend(value.map(|value| Column {
                    pixels: pixel..change,
                    values: Extremes::of(value),
                }));
                pixel = change;
                continue;
            }
            let rest = self.changes.get(index..).unwrap_or_default();
            let next = index + rest.partition_point(|change| scale.pixel(*change) <= pixel);
            let Some(within) = self.extremes(index..next) else {
                break;
            };
            columns.push(Column {
                pixels: pixel..pixel + 1,
                values: value.map_or(within, |value| within.with(Extremes::of(value))),
            });
            value = self.values.get(next - 1).copied();
            index = next;
            pixel += 1;
        }
        columns
    }

    fn extremes(&self, range: Range<usize>) -> Option<Extremes> {
        if range.is_empty() {
            return None;
        }
        let leaves = self.extremes.len() / 2;
        let (mut start, mut end) = (range.start + leaves, range.end + leaves);
        let mut found = Extremes::NONE;
        let mut add = |node: usize| {
            found = found.with(self.extremes.get(node).copied().unwrap_or(Extremes::NONE));
        };
        while start < end {
            if start % 2 == 1 {
                add(start);
                start += 1;
            }
            if end % 2 == 1 {
                end -= 1;
                add(end);
            }
            start /= 2;
            end /= 2;
        }
        Some(found)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn column(pixels: Range<i32>, least: u64, most: u64) -> Column {
        Column {
            pixels,
            values: Extremes { least, most },
        }
    }

    #[test]
    fn a_change_is_a_line_from_the_old_value_to_the_new() {
        let steps = Steps::new([(10, 5), (20, 2)], 25);
        let columns = steps.columns(&Scale::new(&(0.0..30.0), 30));
        assert_eq!(
            columns,
            [
                column(10..11, 5, 5),
                column(11..20, 5, 5),
                column(20..21, 2, 5),
                column(21..25, 2, 2),
            ]
        );
    }

    #[test]
    fn a_peak_within_a_pixel_is_drawn() {
        let steps = Steps::new([(0, 1), (52, 9), (53, 2)], 100);
        let columns = steps.columns(&Scale::new(&(0.0..100.0), 10));
        assert_eq!(columns[2], column(5..6, 1, 9));
        assert_eq!(columns[3], column(6..10, 2, 2));
    }

    #[test]
    fn what_was_before_is_known_at_the_left_edge() {
        let steps = Steps::new([(10, 5)], 1000);
        let columns = steps.columns(&Scale::new(&(500.0..600.0), 10));
        assert_eq!(columns, [column(0..10, 5, 5)]);
    }

    #[test]
    fn those_at_once_are_counted() {
        let steps = Steps::counting([0..10, 5..20, 10..15, 40..50, 60..60], &(0..100));
        let counts: Vec<_> = [0, 5, 10, 15, 20, 45, 60].iter().map(|at| steps.at(*at)).collect();
        assert_eq!(counts, [1, 2, 2, 1, 0, 1, 0].map(Some));
        assert_eq!(steps.most(), 2);
        assert_eq!(steps.stretch_around(7), 0..20);
        assert_eq!(steps.stretch_around(45), 40..50);
        let to_the_end = Steps::counting(std::iter::once(0..100), &(0..100));
        assert_eq!(to_the_end.at(100), Some(1));
    }

    #[test]
    fn the_peak_is_that_of_what_is_shown() {
        let steps = Steps::counting([0..100, 10..90, 20..30, 50..60], &(0..100));
        assert_eq!(steps.peak(&(0..100)), Some((20, 3)));
        assert_eq!(steps.peak(&(35..100)), Some((50, 3)));
        assert_eq!(steps.peak(&(55..100)), Some((55, 3)));
        assert_eq!(steps.peak(&(95..96)), Some((95, 1)));
        assert_eq!(steps.peak(&(0..20)), Some((10, 2)));
        assert_eq!(Steps::default().peak(&(0..100)), None);
        assert!(Steps::default().is_empty() && !steps.is_empty());
    }

    proptest! {
        #[test]
        fn every_pixel_has_the_extremes_of_its_time(
            changes in prop::collection::vec((0..1000_i64, 0..50_u64), 0..100),
            start in 0.0..900.0,
            length in 1.0..1000.0,
            width in 1..200,
        ) {
            let steps = Steps::new(changes, 1000);
            let scale = Scale::new(&(start..start + length), width);
            let columns = steps.columns(&scale);
            prop_assert!(columns.len() <= width as usize);
            for pair in columns.windows(2) {
                prop_assert_eq!(pair[0].pixels.end, pair[1].pixels.start);
            }
            for pixel in 0..width {
                let before = steps.changes.partition_point(|change| scale.pixel(*change) < pixel);
                let after = steps.changes.partition_point(|change| scale.pixel(*change) <= pixel);
                let expected = steps
                    .values
                    .get(before.saturating_sub(1)..after)
                    .filter(|_| pixel < scale.pixel_after(steps.end))
                    .and_then(|values| Some((*values.iter().min()?, *values.iter().max()?)));
                let drawn = columns
                    .iter()
                    .find(|column| column.pixels.contains(&pixel))
                    .map(|column| (column.values.least, column.values.most));
                prop_assert_eq!(drawn, expected, "{}", pixel);
            }
        }
    }
}
