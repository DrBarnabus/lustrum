//! Keeps what is being read where it is when rows come and go above it.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    App, Bounds, ElementId, Entity, IntoElement, Pixels, Point, ScrollHandle, Styled, Window, canvas, point, px,
};

use super::roving::{Roving, neighbour_left};

/// Where the rows of a list were when they were last laid out.
#[derive(Clone, Default)]
pub struct RowBounds(Rc<Cell<Option<Bounds<Pixels>>>>);

impl RowBounds {
    /// A child of the rows, which have to be `relative`.
    pub fn measure(&self) -> impl IntoElement + use<> {
        let measured = self.0.clone();
        canvas(move |bounds, _, _| measured.set(Some(bounds)), |_, (), _, _| {})
            .absolute()
            .inset_0()
    }
}

/// A list whose rows are all of the same height.
pub struct ListRows<K> {
    /// What decides on the rows apart from the data. If it changes, they are others because somebody wanted that.
    pub of: K,
    pub rows: Vec<ElementId>,
    /// How many there are below them that only open or fold the list, which nobody reads.
    pub controls: usize,
    pub bounds: RowBounds,
    pub stops: Entity<Roving>,
}

/// The lists that scroll together, from the top, as they were last drawn.
pub struct KeptPlace<K>(Vec<ListRows<K>>);

impl<K> Default for KeptPlace<K> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K> ListRows<K> {
    fn height_in_rows(&self) -> usize {
        self.rows.len() + self.controls
    }
}

impl<K: PartialEq> KeptPlace<K> {
    pub fn forget(&mut self) {
        self.0.clear();
    }

    /// Scrolls along with the row that is being read. Has to be called before what scrolls is laid out with the lists.
    pub fn follow(
        &mut self,
        lists: Vec<ListRows<K>>,
        row_height: Pixels,
        scroll: &ScrollHandle,
        window: &Window,
        cx: &App,
    ) {
        let before = std::mem::replace(&mut self.0, lists);
        let now = &self.0;
        let are_the_same_lists =
            before.len() == now.len() && before.iter().zip(now).all(|(before, now)| before.of == now.of);
        let is_unchanged =
            |(before, now): (&ListRows<K>, &ListRows<K>)| before.rows == now.rows && before.controls == now.controls;
        if !are_the_same_lists || before.iter().zip(now).all(is_unchanged) {
            return;
        }
        let laid_out: Vec<_> = before
            .iter()
            .map(|list| {
                let stops = list.stops.read(cx);
                let is_focused = |row: &ElementId| stops.stop(row).is_some_and(|stop| stop.is_focused(window));
                LaidOut {
                    bounds: list.bounds.0.get(),
                    count: list.rows.len(),
                    height_in_rows: list.height_in_rows(),
                    focused: list.rows.iter().position(is_focused),
                }
            })
            .collect();
        let hand = Hand {
            pointer: window.mouse_position(),
            is_at_keyboard: window.last_input_was_keyboard(),
        };
        let Some((list, row)) = being_read(&laid_out, &hand, scroll.bounds(), scroll.offset().y) else {
            return;
        };
        let above = before.iter().zip(now).take(list);
        let above: isize = above
            .map(|(before, now)| now.height_in_rows() as isize - before.height_in_rows() as isize)
            .sum();
        let within = before.get(list).zip(now.get(list));
        let by = above + within.map_or(0, |(before, now)| shift(&before.rows, &now.rows, row));
        if by != 0 {
            let offset = scroll.offset();
            let down = window.pixel_snap(row_height) * by as f32;
            // The layout keeps it from going past the end.
            scroll.set_offset(point(offset.x, (offset.y - down).min(px(0.))));
        }
    }
}

struct LaidOut {
    bounds: Option<Bounds<Pixels>>,
    count: usize,
    height_in_rows: usize,
    focused: Option<usize>,
}

struct Hand {
    pointer: Point<Pixels>,
    is_at_keyboard: bool,
}

/// Which row of which list is being read: the one under the pointer, the focused one, or else the first in view. The
/// focused one comes first if the keyboard was used last, because a click leaves the focus where it was. There is none
/// while nobody has scrolled, or while the lists only begin in the lower half of the view.
fn being_read(lists: &[LaidOut], hand: &Hand, seen: Bounds<Pixels>, offset: Pixels) -> Option<(usize, usize)> {
    let focused = find_row(lists, |list, rows, height| {
        list.focused.filter(|at| {
            let top = rows.top() + height * *at as f32;
            top + height > seen.top() && top < seen.bottom()
        })
    });
    let under_pointer = find_row(lists, |_, rows, height| {
        let is_over = rows.contains(&hand.pointer) && seen.contains(&hand.pointer);
        is_over.then(|| ((hand.pointer.y - rows.top()) / height).floor() as usize)
    });
    let first = find_row(lists, |_, rows, height| {
        let is_scrolled_to = offset < px(0.) && rows.top() < seen.center().y;
        is_scrolled_to.then(|| ((seen.top() - rows.top()) / height - 0.01).ceil().max(0.) as usize)
    });
    let chosen = if hand.is_at_keyboard {
        focused.or(under_pointer)
    } else {
        under_pointer.or(focused)
    };
    chosen.or(first)
}

/// `row` gets the bounds of all rows of a list, and the height of each.
fn find_row(
    lists: &[LaidOut],
    row: impl Fn(&LaidOut, Bounds<Pixels>, Pixels) -> Option<usize>,
) -> Option<(usize, usize)> {
    lists.iter().enumerate().find_map(|(place, list)| {
        let rows = list.bounds.filter(|_| list.count > 0)?;
        let row = row(list, rows, rows.size.height / list.height_in_rows as f32)?;
        (row < list.count).then_some((place, row))
    })
}

/// By how many rows the one at `at` moves down. If it has gone, its neighbour takes its place.
fn shift<T: PartialEq>(before: &[T], now: &[T], at: usize) -> isize {
    let place = |row: &T| now.iter().position(|other| other == row);
    let Some(left) = neighbour_left(before, at, |row| place(row).is_some()) else {
        return 0;
    };
    let from = if left > at { at } else { left };
    let to = before.get(left).and_then(place);
    to.map_or(0, |to| to as isize - from as isize)
}

#[cfg(test)]
mod tests {
    use gpui_kit::size;

    use super::*;

    #[test]
    fn what_is_read_moves_with_what_comes_and_goes_above_it() {
        let rows = |rows: &'static str| rows.chars().collect::<Vec<_>>();
        for (before, now, at, by) in [
            ("abcd", "abcd", 2, 0),
            ("abcd", "xyabcd", 2, 2),
            ("abcd", "bcdx", 2, -1),
            ("abcd", "cabd", 2, -2),
            ("abcd", "xabd", 2, 1),
            ("abcd", "xab", 3, 1),
            ("abcd", "xyz", 1, 0),
            ("abcd", "", 1, 0),
        ] {
            assert_eq!(shift(&rows(before), &rows(now), at), by, "{before} {now} {at}");
        }
    }

    #[test]
    fn what_was_used_last_comes_first_and_the_first_in_view_last() {
        let list = |top: f32, count: usize, focused| LaidOut {
            bounds: Some(Bounds::new(
                point(px(0.), px(top)),
                size(px(100.), px(10. * count as f32)),
            )),
            count,
            height_in_rows: count,
            focused,
        };
        let seen = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
        let nowhere = point(px(500.), px(500.));
        let read_with = |lists: &[LaidOut], pointer, is_at_keyboard, offset: f32| {
            let hand = Hand {
                pointer,
                is_at_keyboard,
            };
            being_read(lists, &hand, seen, px(offset))
        };
        let read = |lists: &[LaidOut], pointer, offset| read_with(lists, pointer, true, offset);

        let lists = [list(-45., 10, None), list(70., 10, Some(1))];
        assert_eq!(read(&lists, point(px(5.), px(12.)), -200.), Some((1, 1)));
        assert_eq!(read_with(&lists, point(px(5.), px(12.)), false, -200.), Some((0, 5)));
        assert_eq!(read_with(&lists, nowhere, false, -200.), Some((1, 1)));
        let lists = [list(-45., 10, None), list(70., 10, Some(8))];
        assert_eq!(
            read(&lists, point(px(5.), px(12.)), -200.),
            Some((0, 5)),
            "out of sight"
        );
        assert_eq!(read(&lists, nowhere, -200.), Some((0, 5)));
        assert_eq!(read(&lists, nowhere, 0.), None, "nobody has scrolled");

        let lists = [list(-200., 10, None), list(-25., 10, None)];
        assert_eq!(read(&lists, nowhere, -300.), Some((1, 3)));
        assert_eq!(read(&[list(60., 10, None)], nowhere, -300.), None, "in the lower half");
        assert_eq!(read(&[list(0., 0, None)], nowhere, -300.), None);

        let with_control = LaidOut {
            count: 9,
            ..list(-85., 10, None)
        };
        let lists = [with_control, list(25., 10, None)];
        assert_eq!(
            read(&lists, point(px(5.), px(10.)), -300.),
            Some((1, 0)),
            "not the control"
        );
    }
}
