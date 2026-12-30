use gpui_kit::{App, Div, FocusHandle, InteractiveElement, Pixels, Styled, Window, div, px, transparent_black};

use super::{ActiveColours, size};

pub trait FocusRingInside: InteractiveElement + Styled {
    /// Shows the keyboard focus along the inner edge, where there is no room around it. Its width is a border, which
    /// takes that much from the padding.
    fn focus_ring_inside(self, cx: &App) -> Self {
        let ring = cx.colours().accent;
        self.border(size::FOCUS_RING_WIDTH)
            .border_color(transparent_black())
            .focus_visible(|style| style.border_color(ring))
    }
}

impl<E: InteractiveElement + Styled> FocusRingInside for E {}

/// A child that shows the keyboard focus of a control with a border of 1 pixel, by a ring with a gap around it.
pub fn focus_ring_around(control: &FocusHandle, window: &Window, cx: &App) -> Option<Div> {
    focus_ring_around_rounded(control, size::CONTROL_RADIUS, window, cx)
}

/// Like [`focus_ring_around`], for something with other corners than a control.
pub fn focus_ring_around_rounded(control: &FocusHandle, radius: Pixels, window: &Window, cx: &App) -> Option<Div> {
    let is_visible = control.is_focused(window) && window.last_input_was_keyboard();
    let distance = px(1.) + size::FOCUS_RING_GAP + size::FOCUS_RING_WIDTH;
    is_visible.then(|| {
        div()
            .absolute()
            .inset(-distance)
            .border(size::FOCUS_RING_WIDTH)
            .border_color(cx.colours().accent)
            .rounded(radius + size::FOCUS_RING_GAP + size::FOCUS_RING_WIDTH)
    })
}
