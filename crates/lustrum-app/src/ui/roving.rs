use std::collections::HashMap;

use gpui_kit::{App, Axis, Context, ElementId, Entity, FocusHandle, KeyDownEvent, Window};

/// Makes rows, or what stands in a row, one stop of the Tab key, within which the arrow keys, `Home` and `End` move. The
/// focus of each outlasts new ones around it.
#[derive(Default)]
pub struct Roving {
    current: Option<ElementId>,
    handles: HashMap<ElementId, FocusHandle>,
    order: Vec<ElementId>,
}

impl Roving {
    /// The stops of a list, which are forgotten once it isn't drawn.
    pub fn of(list: ElementId, rows: &[ElementId], window: &mut Window, cx: &mut App) -> Entity<Self> {
        Self::of_kept(None, list, rows, window, cx)
    }

    /// Those that a page keeps, or else as [`of`](Self::of).
    pub fn of_kept(
        kept: Option<Entity<Self>>,
        list: ElementId,
        rows: &[ElementId],
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let roving = kept.unwrap_or_else(|| window.use_keyed_state(list, cx, |_, _| Self::default()));
        roving.update(cx, |roving, cx| roving.arrange(rows, window, cx));
        roving
    }

    /// The focus of a row, which the Tab key goes to if it is the current one.
    pub fn stop(&self, row: &ElementId) -> Option<FocusHandle> {
        let handle = self.handles.get(row)?;
        Some(handle.clone().tab_stop(self.is_current(row)))
    }

    pub fn is_current(&self, row: &ElementId) -> bool {
        self.current.as_ref() == Some(row)
    }

    pub fn current(&self) -> Option<FocusHandle> {
        self.handles.get(self.current.as_ref()?).cloned()
    }

    /// For a row that something else than the focus has led to, so that the Tab key goes there as well.
    pub fn set_current(&mut self, row: ElementId) {
        self.current = Some(row);
    }

    /// Gives the focus to a row that the next frame shows, even if the last one didn't.
    pub fn focus(&mut self, row: ElementId, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.handles.entry(row.clone()).or_insert_with(|| cx.focus_handle());
        handle.focus(window, cx);
        self.current = Some(row);
    }

    /// Has to be called before each frame that shows them. If the one with the focus has gone, a neighbour gets it.
    pub fn arrange(&mut self, rows: &[ElementId], window: &mut Window, cx: &mut Context<Self>) {
        let gone = self.order.iter().position(|row| {
            let is_focused = self.handles.get(row).is_some_and(|handle| handle.is_focused(window));
            is_focused && !rows.contains(row)
        });
        let heir = gone.and_then(|at| {
            let neighbour = neighbour_left(&self.order, at, |row| rows.contains(row));
            let neighbour = neighbour.and_then(|at| self.order.get(at)).cloned();
            neighbour.or_else(|| rows.get(at).or_else(|| rows.last()).cloned())
        });
        self.order = rows.to_vec();
        self.handles.retain(|row, _| rows.contains(row));
        for row in rows {
            self.handles.entry(row.clone()).or_insert_with(|| cx.focus_handle());
        }
        if let Some((row, handle)) = heir.and_then(|row| Some((row.clone(), self.handles.get(&row)?))) {
            handle.focus(window, cx);
            self.current = Some(row);
            window.on_next_frame(|window, _| window.refresh());
        }
        let focused = self.handles.iter().find(|(_, handle)| handle.is_focused(window));
        if let Some((row, _)) = focused {
            self.current = Some(row.clone());
        }
        if !self.current.as_ref().is_some_and(|current| rows.contains(current)) {
            self.current = rows.first().cloned();
        }
    }

    pub fn follow_key(
        roving: &Entity<Self>,
        rows: &[ElementId],
        axis: Axis,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut App,
    ) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let current = roving.read(cx).current.as_ref();
        let Some(at) = rows.iter().position(|row| Some(row) == current) else {
            return;
        };
        let last = rows.len().saturating_sub(1);
        let to = match (event.keystroke.key.as_str(), axis) {
            ("up", Axis::Vertical) | ("left", Axis::Horizontal) => at.saturating_sub(1),
            ("down", Axis::Vertical) | ("right", Axis::Horizontal) => (at + 1).min(last),
            ("home", _) => 0,
            ("end", _) => last,
            _ => return,
        };
        cx.stop_propagation();
        Self::go(roving, rows, to, window, cx);
    }

    /// Moves by this many rows, and never beyond the first or the last.
    pub fn go_by(roving: &Entity<Self>, rows: &[ElementId], by: isize, window: &mut Window, cx: &mut App) {
        let current = roving.read(cx).current.as_ref();
        if let Some(at) = rows.iter().position(|row| Some(row) == current) {
            let to = at.saturating_add_signed(by).min(rows.len().saturating_sub(1));
            Self::go(roving, rows, to, window, cx);
        }
    }

    fn go(roving: &Entity<Self>, rows: &[ElementId], to: usize, window: &mut Window, cx: &mut App) {
        let Some(row) = rows.get(to) else { return };
        let Some(handle) = roving.read(cx).handles.get(row).cloned() else {
            return;
        };
        roving.update(cx, |roving, cx| {
            roving.current = Some(row.clone());
            cx.notify();
        });
        handle.focus(window, cx);
    }
}

/// Where the nearest row is that is still there once the one at `at` has gone, first below it and then above.
pub(super) fn neighbour_left<T>(rows: &[T], at: usize, is_left: impl Fn(&T) -> bool) -> Option<usize> {
    let (above, below) = rows.split_at_checked(at)?;
    let below = below.iter().position(&is_left).map(|down| at + down);
    below.or_else(|| above.iter().rposition(is_left))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_neighbour_is_the_next_one_that_is_left_or_else_the_one_before() {
        let left = |rows: &str, at| neighbour_left(&['a', 'b', 'c', 'd'], at, |row| rows.contains(*row));
        assert_eq!(left("abd", 2), Some(3));
        assert_eq!(left("ab", 2), Some(1));
        assert_eq!(left("abcd", 2), Some(2));
        assert_eq!(left("", 2), None);
    }
}
