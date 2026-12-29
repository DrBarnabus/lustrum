use gpui_kit::{
    Div, IntoElement, ParentElement, ScrollHandle, Stateful, StatefulInteractiveElement, Styled,
    component::scroll::ScrollableElement, div,
};

/// The scroll area of a page. Tab scrolls to what gets the focus, and whatever is on the page has the wheel first.
#[cfg_attr(not(test), expect(dead_code))]
pub fn scroll_area(scroll: &ScrollHandle, page: Stateful<Div>) -> impl IntoElement + use<> {
    div()
        .relative()
        .size_full()
        .child(page.size_full().overflow_y_scroll().track_scroll(scroll))
        .vertical_scrollbar(scroll)
}
