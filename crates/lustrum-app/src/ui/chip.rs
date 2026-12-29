use gpui_kit::{
    App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, base, div, prelude::FluentBuilder, px,
};

use super::{ActiveColours, FocusRingInside, HoverText, Icon, TextStyles, size};

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    label: SharedString,
    values: SharedString,
    name: SharedString,
    details: SharedString,
    is_expanded: bool,
    is_code: bool,
    focus: FocusHandle,
    on_open: OnClick,
    on_remove: OnClick,
}

impl Chip {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        values: impl Into<SharedString>,
        focus: &FocusHandle,
        on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        on_remove: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        let (label, values) = (label.into(), values.into());
        let name: SharedString = format!("{label}: {values}").into();
        Self {
            id: id.into(),
            details: name.clone(),
            name,
            label,
            values,
            is_expanded: false,
            is_code: false,
            focus: focus.clone(),
            on_open: Box::new(on_open),
            on_remove: Box::new(on_remove),
        }
    }

    pub fn read_as(mut self, name: impl Into<SharedString>) -> Self {
        self.name = name.into();
        self
    }

    pub fn details(mut self, details: impl Into<SharedString>) -> Self {
        self.details = details.into();
        self
    }

    pub fn code(mut self, is_code: bool) -> Self {
        self.is_code = is_code;
        self
    }

    pub fn expanded(mut self, is_expanded: bool) -> Self {
        self.is_expanded = is_expanded;
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colours = cx.colours();
        let inner = size::CONTROL_HEIGHT - px(2.);
        let remove = format!("Remove the {} filter", self.label.to_lowercase());
        let on_open = self.on_open;
        let on_remove = self.on_remove;
        let quiet = |icon: Icon| icon.with_size(px(12.)).text_color(colours.quiet_text);
        let open = base::Button::new("open")
            .track_focus(&self.focus)
            .accessibility_label(self.name)
            .aria_expanded(self.is_expanded)
            .on_click(move |click, window, cx| on_open(click, window, cx))
            .gap(px(6.))
            .h(inner)
            .min_w_0()
            .px(px(6.))
            .rounded(size::CONTROL_RADIUS)
            .body()
            .whitespace_nowrap()
            .focus_ring_inside(cx)
            .hover(|style| style.bg(colours.hover))
            .child(div().flex_none().text_color(colours.quiet_text).child(self.label))
            .child(
                div()
                    .max_w(px(220.))
                    .truncate()
                    .when(self.is_code, TextStyles::distinct_letters)
                    .child(self.values),
            )
            .child(quiet(Icon::ChevronDown))
            .map(|button| {
                if self.is_expanded {
                    button.into_any_element()
                } else {
                    button.hover_text(self.details).into_any_element()
                }
            });
        let remove = base::Button::new("remove")
            .accessibility_label(remove.clone())
            .on_click(move |click, window, cx| on_remove(click, window, cx))
            .flex_none()
            .h(inner)
            .px(px(4.))
            .rounded(size::CONTROL_RADIUS)
            .focus_ring_inside(cx)
            .hover(|style| style.bg(colours.hover))
            .child(quiet(Icon::Remove))
            .hover_text(remove);
        div()
            .id(self.id)
            .flex()
            .items_center()
            .h(size::CONTROL_HEIGHT)
            .min_w_0()
            .border_1()
            .border_color(colours.strong_line)
            .rounded(size::CONTROL_RADIUS)
            .child(open)
            .child(remove)
    }
}
