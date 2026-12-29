use gpui_kit::{
    Action, AnyView, App, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window,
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

    #[expect(dead_code)]
    fn hover_details(self, title: SharedString, values: Vec<(SharedString, SharedString)>) -> Self {
        self.tooltip(move |window, cx| hover_details(title.clone(), values.clone(), window, cx))
    }
}

impl<E: StatefulInteractiveElement> HoverText for E {}

fn styled(text: &SharedString) -> Tooltip {
    Tooltip::new(text.clone()).label().px(px(10.)).py(px(6.))
}

/// Hover text with a title and labelled values below it.
#[expect(dead_code)]
pub fn hover_details(
    title: SharedString,
    values: Vec<(SharedString, SharedString)>,
    window: &mut Window,
    cx: &mut App,
) -> AnyView {
    let content = move |_: &mut Window, cx: &mut App| {
        let labels = values.iter().map(|(label, _)| div().child(label.clone()));
        let texts = values.iter().map(|(_, value)| div().child(value.clone()));
        div()
            .flex()
            .flex_col()
            .max_w(px(420.))
            .child(div().strong().child(title.clone()))
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .child(div().flex_none().text_color(cx.colours().quiet_text).children(labels))
                    .child(div().children(texts)),
            )
    };
    Tooltip::element(content)
        .label()
        .px(px(10.))
        .py(px(6.))
        .build(window, cx)
}
