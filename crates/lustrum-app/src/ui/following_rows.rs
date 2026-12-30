use std::{cell::Cell, ops::Range, rc::Rc};

use gpui_kit::{
    AnyElement, App, Bounds, FollowMode, IntoElement, ListAlignment, ListOffset, ListState, ParentElement, Pixels,
    Styled, Window, canvas, component::scroll::Scrollbar, div, list, px,
};

const DRAWN_BEYOND_VIEW: Pixels = px(200.);
/// What scrolling can be out by.
const ROUNDED: Pixels = px(0.5);
/// What stays in view from before a page up or down.
const KEPT_IN_VIEW: Pixels = px(40.);

/// How far [`following_rows`] are scrolled, which outlasts them. They follow their end until somebody scrolls away from
/// it, and again once the end is in sight. Until then, what is in view stays where it is on the screen, even if the top of
/// the view moves.
#[derive(Clone)]
pub struct FollowScroll(ListState, Rc<Rest>);

#[derive(Default)]
struct Rest {
    top_of_view: Cell<Option<Pixels>>,
    /// How much further to scroll in the next frame, once all rows are measured.
    remaining: Cell<Pixels>,
}

impl FollowScroll {
    pub fn new() -> Self {
        // Without the height of every row, the scrollbar would be wrong, and nobody would know where the end is.
        let rows = ListState::new(0, ListAlignment::Top, DRAWN_BEYOND_VIEW).measure_all();
        rows.set_follow_mode(FollowMode::Tail);
        Self(rows, Rc::default())
    }

    pub fn reset(&self, count: usize) {
        self.0.reset(count);
        self.follow();
    }

    /// Takes rows away, and then puts new ones in. What is in view is only kept if [`Self::put`] comes after it.
    pub fn replace(&self, gone: &[Range<usize>], added: &[Range<usize>]) {
        for rows in gone {
            self.0.splice(rows.clone(), 0);
        }
        for rows in added {
            self.0.splice(rows.start..rows.start, rows.len());
            self.0.remeasure_items(rows.clone());
        }
    }

    pub fn is_following(&self) -> bool {
        self.0.is_following_tail()
    }

    pub fn follow(&self) {
        self.0.set_follow_mode(FollowMode::Tail);
    }

    pub fn stop_following(&self) {
        self.0.pause_following_tail();
    }

    /// Always so if all rows fit.
    pub fn is_end_in_sight(&self) -> bool {
        self.is_following()
            || self.0.max_offset_for_scrollbar().y <= px(0.)
            || self.0.is_scrolled_to_end().unwrap_or(false)
    }

    /// How far a row is below the top of the view, or above it if this is negative. `None` if it is out of view.
    pub fn place_of(&self, row: usize) -> Option<Pixels> {
        let view = self.0.viewport_bounds();
        let place = self.0.bounds_for_item(row)?.top() - view.top() - self.1.remaining.get();
        (place < view.size.height).then_some(place)
    }

    /// The row at the top of the view, and how much of it is above.
    pub fn top(&self) -> (usize, Pixels) {
        let top = self.0.logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    }

    /// Scrolls until a row is this far below the top of the view, as far as there are rows to fill it. Follows the end if
    /// there is no such row.
    pub fn put(&self, row: usize, place: Pixels) {
        self.0.scroll_to(ListOffset {
            item_ix: row,
            offset_in_item: px(0.),
        });
        self.1.remaining.set(-place);
    }

    /// Whether all of a row is in view, but for what rounding hides of it.
    pub fn shows(&self, row: usize) -> bool {
        let view = self.0.viewport_bounds();
        let bounds = self.0.bounds_for_item(row);
        bounds.is_some_and(|row| row.top() >= view.top() - ROUNDED && row.bottom() <= view.bottom() + ROUNDED)
    }

    /// Does the rest of the scrolling just before the rows are drawn.
    fn settle(
        &self,
        view: Bounds<Pixels>,
        kept: Option<usize>,
        blank_rows: impl FnOnce() -> AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        let before = self.1.top_of_view.replace(Some(view.top()));
        let moved = before.map_or(px(0.), |before| view.top() - before);
        let by = self.1.remaining.take() + moved;
        let top = self.0.logical_scroll_top();
        let is_following = self.is_following() && kept.is_none();
        if by == px(0.) || is_following || top.item_ix >= self.0.item_count() {
            return;
        }
        // Rows that aren't measured yet have no height to scroll by, and only drawing them measures them.
        let mut rows = blank_rows();
        rows.layout_as_root(view.size.into(), window, cx);
        let _ = window.transact(|window| {
            rows.prepaint_at(view.origin, window, cx);
            Err::<(), ()>(())
        });
        self.0.scroll_to(top);
        self.0.scroll_by(by);
        if let Some(kept) = kept {
            self.bring_into(view, kept);
        }
    }

    fn bring_into(&self, view: Bounds<Pixels>, row: usize) {
        match self.0.bounds_for_item(row) {
            Some(row) if row.top() >= view.top() => self.0.scroll_by((row.bottom() - view.bottom()).max(px(0.))),
            _ => self.0.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            }),
        }
    }

    /// Scrolls no further than it takes to have all of a row in view, which then stays there.
    pub fn reveal(&self, row: usize) {
        self.stop_following();
        self.1.remaining.take();
        self.0.scroll_to_reveal_item(row);
    }

    pub fn scroll_by_page(&self, pages: f32) {
        self.0.scroll_by(self.page() * pages);
    }

    pub fn page(&self) -> Pixels {
        (self.0.viewport_bounds().size.height - KEPT_IN_VIEW).max(KEPT_IN_VIEW)
    }
}

/// Rows of any height, of which only those in view are drawn, with a scrollbar. The one that is `kept` stays in view,
/// whatever becomes of the others. `on_layout` is called once it is known what is in view, and anything that it finds
/// different has to be drawn again.
///
/// `blank_row` is as high as the row, and has no ID, role or focus, because it can be drawn in the same frame.
pub fn following_rows(
    scroll: &FollowScroll,
    kept: Option<usize>,
    on_layout: impl FnOnce(&mut Window, &mut App) + 'static,
    blank_row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
    row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> impl IntoElement {
    let before = scroll.clone();
    let blank_rows = move || list(before.0.clone(), blank_row).size_full().into_any_element();
    let before = scroll.clone();
    div()
        .relative()
        .size_full()
        .child(
            canvas(
                move |view, window, cx| before.settle(view, kept, blank_rows, window, cx),
                |_, (), _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .child(list(scroll.0.clone(), row).size_full())
        .child(canvas(move |_, window, cx| on_layout(window, cx), |_, (), _, _| {}).absolute())
        .child(div().absolute().inset_0().child(Scrollbar::vertical(&scroll.0)))
}
