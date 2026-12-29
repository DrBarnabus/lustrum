use std::collections::HashMap;

use gpui_kit::{App, Context, ElementId, Entity, FocusHandle, KeyDownEvent, Window};

/// Makes rows one stop of the Tab key, within which the arrow keys, `Home` and `End` move. The focus of each row
/// outlasts new rows around it.
#[derive(Default)]
pub struct Roving {
    current: Option<ElementId>,
    handles: HashMap<ElementId, FocusHandle>,
    order: Vec<ElementId>,
}

impl Roving {
    pub fn of(list: ElementId, rows: &[ElementId], window: &mut Window, cx: &mut App) -> Entity<Self> {
        let roving = window.use_keyed_state(list, cx, |_, _| Self::default());
        roving.update(cx, |roving, cx| roving.arrange(rows, window, cx));
        roving
    }

    /// The focus of a row, which the Tab key goes to if it is the current one.
    pub fn stop(&self, row: &ElementId) -> Option<FocusHandle> {
        let handle = self.handles.get(row)?;
        Some(handle.clone().tab_stop(self.current.as_ref() == Some(row)))
    }

    fn arrange(&mut self, rows: &[ElementId], window: &mut Window, cx: &mut Context<Self>) {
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
        let to = match event.keystroke.key.as_str() {
            "up" => at.saturating_sub(1),
            "down" => (at + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        cx.stop_propagation();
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
