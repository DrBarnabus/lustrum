use std::{cell::Cell, ops::Range, rc::Rc};

use gpui_kit::{
    AnyElement, App, ElementId, IntoElement, ParentElement, Pixels, Styled, UniformListScrollHandle, Window,
    component::scroll::Scrollbar, div, point, px, uniform_list,
};

/// Where [`virtual_rows`] have been scrolled to, which outlasts them.
#[derive(Clone)]
pub struct RowScroll {
    list: UniformListScrollHandle,
    /// How many rows the list was last built with.
    count: Rc<Cell<usize>>,
    nominal_height: Pixels,
}

impl RowScroll {
    /// `row_height` is that which each row is styled with.
    pub fn new(row_height: Pixels) -> Self {
        Self {
            list: UniformListScrollHandle::new(),
            count: Rc::default(),
            nominal_height: row_height,
        }
    }

    /// The height that the rows were laid out with, which is a whole number of the screen's pixels.
    pub fn row_height(&self) -> Pixels {
        let count = self.count.get();
        let contents = self.list.0.borrow().last_item_size.map(|size| size.contents.height);
        match contents {
            Some(height) if count > 0 && height > px(0.) => height / count as f32,
            _ => self.nominal_height,
        }
    }

    /// The height of what is in view.
    pub fn height(&self) -> Pixels {
        self.list.0.borrow().base_handle.bounds().size.height
    }

    /// How far down the view is.
    pub fn top(&self) -> Pixels {
        -self.list.0.borrow().base_handle.offset().y
    }

    pub fn scroll_to(&self, top: Pixels) {
        let handle = self.list.0.borrow().base_handle.clone();
        handle.set_offset(point(px(0.), -top.max(px(0.))));
    }

    /// Scrolls no further than it takes to have all of a row in view.
    pub fn reveal(&self, at: usize) {
        let row = self.row_height();
        let (above, below) = (row * at as f32, row * (at + 1) as f32);
        if above < self.top() {
            self.scroll_to(above);
        } else if below > self.top() + self.height() {
            self.scroll_to(below - self.height());
        }
    }

    /// The first row of which the top is in view.
    pub fn first_whole_row(&self) -> usize {
        (self.top() / self.row_height() - 0.01).ceil().max(0.) as usize
    }

    /// The rows that are in view, as far as the last frame tells.
    pub fn in_view(&self, count: usize) -> Range<usize> {
        rows_between(self.top(), self.height(), self.row_height(), count)
    }
}

/// Any number of rows of one height, of which only those in view are drawn, with a scrollbar.
pub fn virtual_rows(
    id: impl Into<ElementId>,
    count: usize,
    scroll: &RowScroll,
    row: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> impl IntoElement {
    scroll.count.set(count);
    let list = uniform_list(id, count, move |range, window, cx| {
        range.map(|at| row(at, window, cx)).collect()
    });
    div()
        .relative()
        .size_full()
        .child(list.size_full().track_scroll(&scroll.list))
        .child(div().absolute().inset_0().child(Scrollbar::vertical(&scroll.list)))
}

fn rows_between(top: Pixels, height: Pixels, row_height: Pixels, count: usize) -> Range<usize> {
    // The list only brings its offset back within its ends when it is laid out.
    let end = (row_height * count as f32 - height).max(px(0.));
    let top = top.clamp(px(0.), end);
    let first = (top / row_height).floor() as usize;
    let last = ((top + height) / row_height).ceil() as usize;
    first.min(count)..last.min(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scroll_past_either_end_still_has_rows_in_view() {
        let rows = |top| rows_between(px(top), px(100.), px(10.), 1_000);
        assert_eq!(rows(1e7), 990..1_000);
        assert_eq!(rows(-50.), 0..10);
        assert_eq!(rows(25.), 2..13);
    }
}
