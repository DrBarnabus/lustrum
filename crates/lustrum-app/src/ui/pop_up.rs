use gpui_kit::{
    Anchor, AnyElement, App, BoxShadow, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, base, div, point, px, rgba,
};

use super::{ActiveColours, FocusRingInside, TextStyles, size};

type Draw = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;

/// A button in the navigation that opens something above itself. `Esc` and a click anywhere else close it, and the focus
/// then returns to the button.
#[derive(IntoElement)]
pub struct PopUp {
    id: ElementId,
    name: SharedString,
    /// Names what opens, for a screen reader.
    title: SharedString,
    label: AnyElement,
    width: Pixels,
    content: Draw,
}

impl PopUp {
    pub fn new<E: IntoElement>(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        title: impl Into<SharedString>,
        label: impl IntoElement,
        width: Pixels,
        content: impl FnOnce(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            title: title.into(),
            label: label.into_any_element(),
            width,
            content: Box::new(|window, cx| content(window, cx).into_any_element()),
        }
    }
}

impl RenderOnce for PopUp {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colours = cx.colours();
        let Self {
            id,
            name,
            title,
            label,
            width,
            content,
        } = self;
        base::Popover::new((id.clone(), "pop-up"))
            .anchor(Anchor::BottomLeft)
            .offset(px(6.))
            .w_full()
            .trigger_with(move |is_open, _, cx| {
                base::Button::new(id)
                    .accessibility_label(name)
                    .aria_expanded(is_open)
                    // The pop-up opens by itself. This tells a screen reader that the button can be pressed.
                    .on_click(|_, _, _| {})
                    .items_start()
                    .justify_start()
                    .w_full()
                    .px(px(8.) - size::FOCUS_RING_WIDTH)
                    .py(px(6.) - size::FOCUS_RING_WIDTH)
                    .rounded(size::CONTROL_RADIUS)
                    .label()
                    .focus_ring_inside(cx)
                    .hover(|style| style.bg(colours.hover))
                    .child(label)
                    .into_any_element()
            })
            .content(move |_, window, cx| {
                div()
                    .id("pop-up-content")
                    .role(Role::Group)
                    .aria_label(title)
                    .w(width)
                    .max_h(window.viewport_size().height - px(120.))
                    .overflow_y_scroll()
                    .bg(colours.pop_up)
                    .border_1()
                    .border_color(colours.hairline)
                    .rounded(px(8.))
                    .shadow(vec![BoxShadow {
                        color: rgba(0x16181d29).into(),
                        offset: point(px(0.), px(6.)),
                        blur_radius: px(20.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .text_color(colours.text)
                    .body()
                    .child(content(window, cx))
            })
    }
}
