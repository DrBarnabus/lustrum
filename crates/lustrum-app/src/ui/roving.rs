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
        Some(handle.clone().tab_stop(self.current.as_ref() == Some(row)))
    }

    pub fn current(&self) -> Option<FocusHandle> {
        self.handles.get(self.current.as_ref()?).cloned()
    }

    /// Has to be called before each frame that shows them. If the one with the focus has gone, a neighbour gets it.
    pub fn arrange(&mut self, rows: &[ElementId], window: &mut Window, cx: &mut Context<Self>) {
        let gone = self.order.iter().position(|row| {
            let is_focused = self.handles.get(row).is_some_and(|handle| handle.is_focused(window));
            is_focused && !rows.contains(row)
        });
        self.order = rows.to_vec();
        self.handles.retain(|row, _| rows.contains(row));
        for row in rows {
            self.handles.entry(row.clone()).or_insert_with(|| cx.focus_handle());
        }
        let heir = gone.and_then(|at| rows.get(at).or_else(|| rows.last()));
        if let Some((row, handle)) = heir.and_then(|row| Some((row, self.handles.get(row)?))) {
            handle.focus(window, cx);
            self.current = Some(row.clone());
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
