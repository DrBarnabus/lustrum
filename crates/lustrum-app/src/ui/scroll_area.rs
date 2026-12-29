use gpui_kit::{
    App, Div, InteractiveElement, IntoElement, KeyBinding, ParentElement, Pixels, ScrollHandle, Stateful,
    StatefulInteractiveElement, Styled, Window, actions, component::scroll::ScrollableElement, div, point, px,
};

actions!(lustrum, [ScrollUp, ScrollDown]);

/// What stays in view from before `Page Up` or `Page Down`.
const KEPT_IN_VIEW: Pixels = px(40.);

/// `context` has to be the outermost one, so that a menu or a calendar has the keys first.
pub fn bind_scroll_keys(context: &str, cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("pageup", ScrollUp, Some(context)),
        KeyBinding::new("pagedown", ScrollDown, Some(context)),
    ]);
}

/// The scroll area of a page. Tab scrolls to what gets the focus, and whatever is on the page has the wheel first.
pub fn scroll_area(scroll: &ScrollHandle, page: Stateful<Div>) -> impl IntoElement + use<> {
    div()
        .relative()
        .size_full()
        .child(page.size_full().overflow_y_scroll().track_scroll(scroll))
        .vertical_scrollbar(scroll)
}

/// Lets `Page Up` and `Page Down` scroll a page from everywhere in `element`, which has to contain whatever has the
/// focus there.
pub fn with_scroll_keys<E: InteractiveElement>(scroll: &ScrollHandle, element: E) -> E {
    let (up, down) = (scroll.clone(), scroll.clone());
    element
        .on_action(move |_: &ScrollUp, window, _| scroll_by_page(&up, 1., window))
        .on_action(move |_: &ScrollDown, window, _| scroll_by_page(&down, -1., window))
}

fn scroll_by_page(scroll: &ScrollHandle, pages: f32, window: &mut Window) {
    let step = (scroll.bounds().size.height - KEPT_IN_VIEW).max(KEPT_IN_VIEW);
    let lowest = -scroll.max_offset().y;
    let offset = scroll.offset();
    let y = (offset.y + step * pages).max(lowest).min(px(0.));
    scroll.set_offset(point(offset.x, y));
    window.refresh();
}
