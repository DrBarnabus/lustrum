use gpui_kit::{App, ElementId, FocusHandle, IntoElement, ScrollHandle, Styled, Window, canvas, point, px};

use super::size;

/// A child that scrolls its parent, which has to be `relative`, into view when the keyboard gives it the focus.
pub fn scroll_on_focus(
    focus: &FocusHandle,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let had_focus = window.use_keyed_state((ElementId::from(focus), "had-focus"), cx, |_, _| false);
    let is_focused = focus.contains_focused(window, cx);
    let is_new = is_focused && !*had_focus.read(cx) && window.last_input_was_keyboard();
    had_focus.update(cx, |had_focus, _| *had_focus = is_focused);
    scrolls_into_view(scroll, is_new)
}

/// A child that scrolls its parent, which has to be `relative`, into view in every frame that it is part of.
pub fn scroll_to(scroll: &ScrollHandle) -> impl IntoElement + use<> {
    scrolls_into_view(scroll, true)
}

fn scrolls_into_view(scroll: &ScrollHandle, is_wanted: bool) -> impl IntoElement + use<> {
    let scroll = scroll.clone();
    canvas(
        move |bounds, window, _| {
            if !is_wanted {
                return;
            }
            let seen = scroll.bounds();
            let above = (seen.top() - bounds.top()).max(px(0.));
            let below = (bounds.bottom() - seen.bottom()).max(px(0.));
            let by = if above > px(0.) {
                above
            } else {
                -below.min(bounds.top() - seen.top())
            };
            if by != px(0.) {
                scroll.set_offset(scroll.offset() + point(px(0.), by));
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    // The ring lies on the border, outside what an absolute child covers.
    .inset(-size::FOCUS_RING_WIDTH)
}
