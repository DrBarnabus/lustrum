use gpui_kit::{
    AnyElement, App, InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, SharedString, Styled,
    Window, component, div, px,
};

use super::{ActiveColours, TextStyles, logo::logo};

/// The top of the window, by which it can be moved. macOS puts the system's buttons on it.
#[derive(IntoElement)]
pub struct TitleBar {
    title: SharedString,
    control: Option<AnyElement>,
}

impl TitleBar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            control: None,
        }
    }

    /// A control at the right end of the bar, left of any window buttons there.
    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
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
        let control = self.control.map(|control| {
            div()
                .flex()
                .mr(px(6.))
                // Keeps a press from moving or maximising the window, or on the top edge from resizing it.
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
                .child(control)
        });
        let bar = component::TitleBar::new().label().bg(cx.colours().frame);
        with_window_buttons(bar.child(title).children(control))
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
