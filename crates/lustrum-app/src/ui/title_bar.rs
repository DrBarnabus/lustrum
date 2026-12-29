use gpui_kit::{App, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, component, div, px};

use super::{ActiveColours, TextStyles, logo::logo};

/// The top of the window, by which it can be moved. macOS puts the system's buttons on it.
#[derive(IntoElement)]
pub struct TitleBar {
    title: SharedString,
}

impl TitleBar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into() }
    }
}

impl RenderOnce for TitleBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let title = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(logo(window))
            .child(self.title);
        with_window_buttons(component::TitleBar::new().label().bg(cx.colours().frame).child(title))
    }
}

#[cfg(not(windows))]
fn with_window_buttons(bar: component::TitleBar) -> impl IntoElement {
    bar
}

/// Beside the bar instead of on it, because Windows would take a button on the bar for a place to move the window by.
#[cfg(windows)]
fn with_window_buttons(bar: component::TitleBar) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .child(div().flex_1().min_w_0().child(bar.window_controls(false)))
        .child(super::window_buttons::WindowButtons)
}
