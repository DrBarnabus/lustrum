use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, SharedString, Styled,
    Window, component, div, px,
};

use super::{ActiveColours, TextStyles, logo::logo};

/// The top of the window, by which it can be moved. macOS puts the system's buttons on it.
#[derive(IntoElement)]
pub struct TitleBar {
    title: SharedString,
    controls: Vec<AnyElement>,
}

impl TitleBar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            controls: Vec::new(),
        }
    }

    /// Controls beside the title.
    pub fn controls(mut self, controls: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.controls = controls.into_iter().map(IntoElement::into_any_element).collect();
        self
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
        let controls = div()
            .flex()
            .gap(px(2.))
            // Keeps a press from moving or maximising the window, or on the top edge from resizing it.
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .children(self.controls);
        let beside = div().flex().items_center().gap(px(14.)).child(title).child(controls);
        let bar = component::TitleBar::new().label().bg(cx.colours().frame);
        with_window_buttons(bar.child(beside))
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
