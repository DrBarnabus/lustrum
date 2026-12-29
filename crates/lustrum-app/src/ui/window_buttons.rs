use gpui_kit::{
    App, InteractiveElement, IntoElement, MouseButton, ParentElement, RenderOnce, Role, StatefulInteractiveElement,
    Styled, TestSupportExt, Window, WindowControlArea,
    component::{Icon, TITLE_BAR_HEIGHT},
    div,
    prelude::FluentBuilder,
    px,
};

use super::ActiveColours;

/// Stands in for GPUI Kit's buttons on Windows, whose top edge resizes the window:
/// <https://github.com/longbridge/gpui-kit/issues/4598>.
#[derive(IntoElement)]
pub struct WindowButtons;

#[derive(Clone, Copy, PartialEq, Eq)]
enum WindowButton {
    Minimise,
    Maximise,
    Restore,
    Close,
}

impl RenderOnce for WindowButtons {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let colours = cx.colours();
        let middle = if window.is_maximized() {
            WindowButton::Restore
        } else {
            WindowButton::Maximise
        };
        div()
            .flex()
            .flex_none()
            .h(TITLE_BAR_HEIGHT)
            .bg(colours.frame)
            .border_b_1()
            .border_color(colours.hairline)
            .children([WindowButton::Minimise, middle, WindowButton::Close].map(|button| button.draw(cx)))
    }
}

impl WindowButton {
    fn draw(self, cx: &App) -> impl IntoElement + use<> {
        let colours = cx.colours();
        let (hover, active, on_hover) = match self {
            Self::Close => (
                colours.failure_mark,
                colours.failure_mark.opacity(0.8),
                colours.on_colour,
            ),
            _ => (colours.hover, colours.track, colours.text),
        };
        div()
            .id(self.name())
            .test_support()
            .role(Role::Button)
            .aria_label(self.name())
            // Windows shows its snap layouts beside this area.
            .window_control_area(self.area())
            .flex()
            .items_center()
            .justify_center()
            .w(px(46.))
            .h_full()
            .text_color(colours.text)
            .hover(|style| style.bg(hover).text_color(on_hover))
            .active(|style| style.bg(active).text_color(on_hover))
            .child(self.icon())
            // Unless the app takes a press for itself, one on the top edge starts to resize the window. Restore is left
            // to Windows, because GPUI can't do it, and a maximised window has no such edge.
            .when(self != Self::Restore, |element| {
                element
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .on_click(move |_, window, _| self.act(window))
            })
    }

    fn act(self, window: &mut Window) {
        match self {
            Self::Minimise => window.minimize_window(),
            Self::Maximise | Self::Restore => window.zoom_window(),
            Self::Close => window.remove_window(),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Minimise => "Minimise",
            Self::Maximise => "Maximise",
            Self::Restore => "Restore",
            Self::Close => "Close",
        }
    }

    fn icon(self) -> Icon {
        let drawing: &[u8] = match self {
            Self::Minimise => include_bytes!("../../icons/window-minimise.svg"),
            Self::Maximise => include_bytes!("../../icons/window-maximise.svg"),
            Self::Restore => include_bytes!("../../icons/window-restore.svg"),
            Self::Close => include_bytes!("../../icons/window-close.svg"),
        };
        Icon::empty().data(drawing).size(px(10.))
    }

    fn area(self) -> WindowControlArea {
        match self {
            Self::Minimise => WindowControlArea::Min,
            Self::Maximise | Self::Restore => WindowControlArea::Max,
            Self::Close => WindowControlArea::Close,
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{
        AppContext, Context, InputEvent, MouseDownEvent, Render, TestAppContext, VisualTestContext, WindowOptions,
        point,
        test::{TestQueryExt, TestWindowExt},
    };

    use super::*;

    struct Buttons;

    impl Render for Buttons {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            WindowButtons
        }
    }

    async fn open(cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(crate::init);
        let opening = cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| cx.new(|_| Buttons)));
        let (window, _) = opening.await.expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| window.render_frame(cx));
        cx
    }

    #[gpui_kit::test]
    async fn a_press_on_the_top_edge_is_not_left_to_windows(cx: &mut TestAppContext) {
        let mut cx = open(cx).await;
        for name in ["Minimise", "Maximise", "Close"] {
            let is_left_to_windows = cx.update(|window, cx| {
                let button = window.find_by_label(name).bounds();
                let press = MouseDownEvent {
                    button: MouseButton::Left,
                    position: point(button.center().x, button.top()),
                    click_count: 1,
                    ..Default::default()
                };
                window.dispatch_event(press.to_platform_input(), cx).propagate
            });
            assert!(!is_left_to_windows, "{name}");
        }
    }

    #[gpui_kit::test]
    async fn a_click_on_the_top_edge_closes_the_window(cx: &mut TestAppContext) {
        let mut window = open(cx).await;
        window.update(|window, cx| {
            let button = window.find_by_label("Close").bounds();
            let edge = point(button.center().x, button.top());
            window.drag(edge, edge, cx);
        });
        window.run_until_parked();

        assert!(cx.windows().is_empty());
    }
}
