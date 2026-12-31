use gpui_kit::{App, IntoElement, ParentElement, Styled, component::ActiveTheme, div, px};

use super::{ActiveColours, TextStyles, size};

/// A command to be run in a terminal, in the system's font for that.
pub fn command(text: &'static str, cx: &App) -> impl IntoElement + Styled + use<> {
    div()
        .px(px(8.))
        .py(px(6.))
        .rounded(size::CONTROL_RADIUS)
        .bg(cx.colours().command)
        .font_family(cx.theme().mono_font_family.clone())
        .label()
        .line_height(px(17.))
        .child(text)
}
