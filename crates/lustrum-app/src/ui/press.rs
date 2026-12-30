use std::{cell::Cell, rc::Rc};

use gpui_kit::{App, InteractiveElement, MouseButton, Window};

/// Whether a mouse button is down on an element, or was when it left it. As long as it is, nothing should move there, or
/// the button is released on something else.
#[derive(Clone, Default)]
pub struct Press(Rc<Cell<bool>>);

impl Press {
    pub fn is_held(&self) -> bool {
        self.0.get()
    }

    /// For an element that isn't drawn any more, and so can't notice the release.
    pub fn forget(&self) {
        self.0.set(false);
    }

    pub fn track<E: InteractiveElement>(
        &self,
        element: E,
        on_release: impl Fn(&mut Window, &mut App) + Clone + 'static,
    ) -> E {
        let held = self.0.clone();
        let release = {
            let held = held.clone();
            move |window: &mut Window, cx: &mut App| {
                if held.replace(false) {
                    on_release(window, cx);
                }
            }
        };
        let (outside, unnoticed) = (release.clone(), release.clone());
        element
            .capture_any_mouse_down(move |_, _, _| held.set(true))
            .capture_any_mouse_up(move |_, window, cx| release(window, cx))
            .on_mouse_up_out(MouseButton::Left, move |_, window, cx| outside(window, cx))
            // It can be released outside the window.
            .on_mouse_move(move |event, window, cx| {
                if event.pressed_button.is_none() {
                    unnoticed(window, cx);
                }
            })
    }
}
