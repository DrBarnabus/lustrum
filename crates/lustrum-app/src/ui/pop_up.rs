use gpui_kit::{
    Anchor, AnyElement, App, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, base,
    component::scroll::ScrollableElement, div, prelude::FluentBuilder, px,
};

use super::{ActiveColours, FocusRingInside, TextStyles, floating, size};

type Draw = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;
type OnOpenChange = Box<dyn Fn(bool, &mut Window, &mut App)>;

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
    is_open: bool,
    on_open_change: OnOpenChange,
    focus: FocusHandle,
    content_focus: Option<FocusHandle>,
}

impl PopUp {
    pub fn new<E: IntoElement>(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        title: impl Into<SharedString>,
        label: impl IntoElement,
        width: Pixels,
        focus: &FocusHandle,
        content: impl FnOnce(&mut Window, &mut App) -> E + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            title: title.into(),
            label: label.into_any_element(),
            width,
            content: Box::new(|window, cx| content(window, cx).into_any_element()),
            is_open: false,
            on_open_change: Box::new(|_, _, _| {}),
            focus: focus.clone(),
            content_focus: None,
        }
    }

    /// Lets what opens have the focus itself, for when the control in it that had it goes.
    pub fn track_content_focus(mut self, focus: &FocusHandle) -> Self {
        self.content_focus = Some(focus.clone());
        self
    }

    /// Whether it is open is for the one who draws it to keep, so that it can be closed from elsewhere.
    pub fn open(mut self, is_open: bool, on_change: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.is_open = is_open;
        self.on_open_change = Box::new(on_change);
        self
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
            is_open,
            on_open_change,
            focus,
            content_focus,
        } = self;
        base::Popover::new((id.clone(), "pop-up"))
            .anchor(Anchor::BottomLeft)
            .offset(px(6.))
            .w_full()
            .open(is_open)
            .on_open_change(move |is_open, window, cx| on_open_change(*is_open, window, cx))
            .trigger_with(move |is_open, _, cx| {
                base::Button::new(id)
                    .track_focus(&focus)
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
                let scroll = window.use_keyed_state("pop-up-scroll", cx, |_, _| ScrollHandle::new());
                let scroll = scroll.read(cx).clone();
                let content = div()
                    .id("pop-up-content")
                    .test_support()
                    .role(Role::Group)
                    .aria_label(title)
                    .when_some(content_focus, |content, focus| content.track_focus(&focus))
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .child(content(window, cx));
                floating(cx)
                    .relative()
                    .flex()
                    .flex_col()
                    .w(width)
                    .max_h(window.viewport_size().height - px(120.))
                    .child(content)
                    // Without it, Tab doesn't scroll to what gets the focus.
                    .vertical_scrollbar(&scroll)
            })
    }
}
