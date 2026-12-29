use gpui_kit::{App, Div, Styled, div, px};

use super::{ActiveColours, size};

/// The bar above a page, for the filter or for whatever takes its place.
pub fn top_bar(cx: &App) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(size::TOP_BAR_HEIGHT)
        .px(size::PAGE_PADDING)
        .border_b_1()
        .border_color(cx.colours().hairline)
}
