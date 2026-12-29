use gpui_kit::{
    AnyElement, App, Hsla, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, TestSupportExt, Window, div, prelude::FluentBuilder, px,
};

use super::{ActiveColours, Icon, TextStyles};

/// Takes the place of what can't be shown, and says why. Its children are buttons that help.
#[derive(IntoElement)]
pub struct Message {
    icon: Icon,
    icon_colour: Option<Hsla>,
    title: SharedString,
    text: SharedString,
    buttons: Vec<AnyElement>,
}

impl Message {
    pub fn new(icon: Icon, title: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            icon,
            icon_colour: None,
            title: title.into(),
            text: text.into(),
            buttons: Vec::new(),
        }
    }

    pub fn icon_colour(mut self, colour: Hsla) -> Self {
        self.icon_colour = Some(colour);
        self
    }
}

impl ParentElement for Message {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.buttons.extend(elements);
    }
}

impl RenderOnce for Message {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let colours = cx.colours();
        let icon = self.icon.with_size(px(20.));
        div()
            .id("message")
            .test_support()
            .role(Role::Status)
            .aria_label(format!("{}. {}", self.title, self.text))
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .px(px(40.))
            .text_center()
            .body()
            .child(icon.text_color(self.icon_colour.unwrap_or(colours.quiet_text)))
            .child(div().mt(px(4.)).strong().child(self.title))
            .child(div().max_w(px(325.)).text_color(colours.quiet_text).child(self.text))
            .when(!self.buttons.is_empty(), |message| {
                message.child(div().flex().mt(px(8.)).gap(px(8.)).children(self.buttons))
            })
    }
}
