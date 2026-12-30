use gpui_kit::{
    Action, AnyView, App, AppContext, Empty, InteractiveElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, TestSupportExt, TextLayout, Window, base::TestTextExt,
    component::tooltip::Tooltip, div, px,
};

use super::{ActiveColours, TextStyles};

pub trait HoverText: StatefulInteractiveElement + Sized {
    fn hover_text(self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.tooltip(move |window, cx| styled(&text).build(window, cx))
    }

    /// Also shows the shortcut of an action, which is shown nowhere else.
    fn hover_text_with_shortcut(self, text: impl Into<SharedString>, action: Box<dyn Action>) -> Self {
        let text = text.into();
        self.tooltip(move |window, cx| styled(&text).action(&*action, None).build(window, cx))
    }

    /// Like [`HoverText::hover_text_with_shortcut`], for an action whose keys only work within a key context.
    fn hover_text_with_shortcut_within(
        self,
        text: impl Into<SharedString>,
        action: Box<dyn Action>,
        context: &'static str,
    ) -> Self {
        let text = text.into();
        self.tooltip(move |window, cx| styled(&text).action(&*action, Some(context)).build(window, cx))
    }

    /// Only if one of these texts was cut short where it was last drawn.
    fn hover_text_if_cut(self, parts: Vec<(TextLayout, SharedString)>) -> Self {
        self.tooltip(move |window, cx| {
            if parts.iter().all(|(layout, full)| layout.text() == full.as_ref()) {
                return cx.new(|_| Empty).into();
            }
            let full: Vec<&str> = parts.iter().map(|(_, full)| full.as_ref()).collect();
            styled(&full.join(", ").into()).build(window, cx)
        })
    }

    fn hover_details(self, title: SharedString, values: Vec<(SharedString, SharedString)>) -> Self {
        self.tooltip(move |window, cx| hover_details(title.clone(), values.clone(), window, cx))
    }
}

impl<E: StatefulInteractiveElement> HoverText for E {}

fn styled(text: &SharedString) -> Tooltip {
    let text = text.clone();
    Tooltip::element(move |_, _| {
        div()
            .id("hover-text")
            .test_support()
            .role(Role::Tooltip)
            .aria_label(text.clone())
            .child(text.clone())
    })
    .label()
    .px(px(10.))
    .py(px(6.))
}

/// Hover text with a title and labelled values below it.
pub fn hover_details(
    title: SharedString,
    values: Vec<(SharedString, SharedString)>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let content = move |_: &mut Window, cx: &mut App| {
        let quiet = cx.colours().quiet_text;
        let text = |text: &SharedString| div().child(text.clone()).test_text(text.clone());
        // Every label, without any height, so that the values of all rows line up.
        let widest = || {
            let labels = values.iter().map(|(label, _)| div().child(label.clone()));
            div().h_0().overflow_hidden().invisible().children(labels)
        };
        let rows = values.iter().map(|(label, value)| {
            div()
                .flex()
                .gap(px(10.))
                .child(div().flex_none().text_color(quiet).child(text(label)).child(widest()))
                .child(div().min_w_0().child(text(value)))
        });
        div()
            .flex()
            .flex_col()
            .max_w(px(420.))
            .child(div().strong().child(title.clone()).test_text(title.clone()))
            .children(rows)
    };
    Tooltip::element(content)
        .label()
        .px(px(10.))
        .py(px(6.))
        .build(window, cx)
}
