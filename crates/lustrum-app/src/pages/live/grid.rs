//! Where the cards of the board stand, group by group.

use std::ops::Range;

pub const PADDING: f32 = 24.;
pub const PADDING_ABOVE: f32 = 18.;
pub const GAP: f32 = 12.;
pub const GAP_BETWEEN_GROUPS: f32 = 20.;
pub const HEADING_HEIGHT: f32 = 18.;
pub const GAP_BELOW_HEADING: f32 = 8.;
pub const CARD_HEIGHT: f32 = 120.;
const LEAST_CARD_WIDTH: f32 = 220.;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grid {
    pub columns: usize,
    /// How many cards each group has.
    groups: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    Up,
    Down,
    First,
    Last,
}

impl Step {
    pub fn of_key(key: &str) -> Option<Self> {
        Some(match key {
            "left" => Self::Left,
            "right" => Self::Right,
            "up" => Self::Up,
            "down" => Self::Down,
            "home" => Self::First,
            "end" => Self::Last,
            _ => return None,
        })
    }
}

impl Grid {
    pub fn new(width: f32, groups: impl IntoIterator<Item = usize>) -> Self {
        let fitting = (width - 2. * PADDING + GAP) / (LEAST_CARD_WIDTH + GAP);
        Self {
            columns: (fitting.max(1.)) as usize,
            groups: groups.into_iter().collect(),
        }
    }

    /// The board is drawn only when it has changed, for which its height has to be known without it.
    pub fn height(&self) -> f32 {
        let groups = self.groups.iter().map(|cards| {
            let rows = cards.div_ceil(self.columns) as f32;
            HEADING_HEIGHT + GAP_BELOW_HEADING + rows * (CARD_HEIGHT + GAP) - GAP
        });
        let gaps = self.groups.len().saturating_sub(1) as f32 * GAP_BETWEEN_GROUPS;
        2. * PADDING_ABOVE + groups.sum::<f32>() + gaps
    }

    /// The card that a step from another one leads to, which is the same one at an edge.
    pub fn step(&self, from: usize, step: Step) -> usize {
        let last = self.groups.iter().sum::<usize>().saturating_sub(1);
        let rows = self.rows();
        let row = rows.iter().position(|row| row.contains(&from));
        let beside = |row: Option<&Range<usize>>| {
            let column = rows
                .iter()
                .find(|row| row.contains(&from))
                .map_or(0, |row| from - row.start);
            row.map_or(from, |row| (row.start + column).min(row.end - 1))
        };
        match step {
            Step::Left => from.saturating_sub(1),
            Step::Right => (from + 1).min(last),
            Step::Up => beside(row.and_then(|row| rows.get(row.checked_sub(1)?))),
            Step::Down => beside(row.and_then(|row| rows.get(row + 1))),
            Step::First => 0,
            Step::Last => last,
        }
    }

    fn rows(&self) -> Vec<Range<usize>> {
        let mut rows = Vec::new();
        let mut start = 0;
        for cards in &self.groups {
            let end = start + cards;
            while start < end {
                let next = (start + self.columns).min(end);
                rows.push(start..next);
                start = next;
            }
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_many_columns_as_fit_cards_of_the_least_width() {
        let columns = |width| Grid::new(width, []).columns;
        assert_eq!((columns(751.), columns(732.), columns(731.)), (3, 3, 2));
        assert_eq!(
            (columns(500.), columns(499.), columns(300.), columns(100.)),
            (2, 1, 1, 1)
        );
    }

    #[test]
    fn the_height_has_room_for_every_row_and_heading() {
        assert_eq!(Grid::new(751., [2]).height(), 18. + 26. + 120. + 18.);
        assert_eq!(Grid::new(751., [2, 5]).height(), 18. + 146. + 20. + 26. + 252. + 18.);
    }

    #[test]
    fn the_arrows_move_in_both_directions_and_over_the_groups() {
        // 0 1
        // 2 3 4
        // 5 6
        // 7
        let grid = Grid::new(751., [2, 5, 1]);
        let steps = |from, steps: &[Step]| steps.iter().fold(from, |at, step| grid.step(at, *step));
        assert_eq!(steps(1, &[Step::Down]), 3);
        assert_eq!(steps(4, &[Step::Up]), 1);
        assert_eq!(steps(4, &[Step::Down, Step::Down]), 7);
        assert_eq!(steps(1, &[Step::Right, Step::Left, Step::Left, Step::Left]), 0);
        assert_eq!(
            (
                grid.step(0, Step::Up),
                grid.step(7, Step::Down),
                grid.step(7, Step::Right)
            ),
            (0, 7, 7)
        );
        assert_eq!((grid.step(4, Step::First), grid.step(4, Step::Last)), (0, 7));
        assert_eq!(Grid::new(751., []).step(0, Step::Last), 0);
    }
}
