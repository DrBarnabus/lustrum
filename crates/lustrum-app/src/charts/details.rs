use std::rc::Rc;

use gpui_kit::{
    AnyView, App, IntoElement, ParentElement, Pixels, Styled, Window, component::tooltip::Tooltip, div,
    prelude::FluentBuilder, px,
};

use crate::ui::{
    ActiveColours, TextStyles,
    drawing::{data_colour, square},
};

const LEAST_WIDTH: Pixels = px(184.);
const MOST_WIDTH: Pixels = px(340.);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub title: String,
    pub is_title_strong: bool,
    pub amount: String,
    pub lines: Vec<String>,
    pub parts: Vec<Part>,
    pub is_by_model: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub colour: Option<usize>,
    pub name: String,
    pub amount: String,
    pub is_meant: bool,
}

impl Details {
    pub fn view(self, window: &mut Window, cx: &mut App) -> AnyView {
        let details = Rc::new(self);
        Tooltip::element(move |_, cx| details.content(cx))
            .label()
            .px(px(10.))
            .py(px(7.))
            .build(window, cx)
    }

    fn content(&self, cx: &App) -> impl IntoElement + use<> {
        let colours = cx.colours();
        let parts = self.parts.iter().map(|part| {
            let name = div().flex_1().min_w_0().truncate().child(part.name.clone());
            div()
                .flex()
                .items_center()
                .gap(px(7.))
                .line_height(px(20.))
                .child(square(data_colour(part.colour, colours)))
                .child(if self.is_by_model {
                    name.distinct_letters()
                } else {
                    name
                })
                .child(div().flex_none().tabular_figures().child(part.amount.clone()))
                .map(|line| {
                    if part.is_meant {
                        line.strong()
                    } else {
                        line.text_color(colours.quiet_text)
                    }
                })
        });
        let title = div()
            .flex()
            .gap(px(16.))
            .body()
            .child(
                div()
                    .flex_1()
                    .whitespace_nowrap()
                    .when(self.is_title_strong, |title| title.strong())
                    .child(self.title.clone()),
            )
            .child(div().flex_none().strong().tabular_figures().child(self.amount.clone()));
        div()
            .flex()
            .flex_col()
            .min_w(LEAST_WIDTH)
            .max_w(MOST_WIDTH)
            .child(title)
            .children(self.lines.iter().map(|line| div().line_clamp(2).child(line.clone())))
            .children(parts)
            .children(
                self.note
                    .clone()
                    .map(|note| div().text_color(colours.quiet_text).child(note)),
            )
    }
}
