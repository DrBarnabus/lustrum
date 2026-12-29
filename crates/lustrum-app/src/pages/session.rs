use gpui_kit::{Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px};
use lustrum_model::SessionKey;

use crate::{
    navigation::{GoBack, Navigation},
    ui::{Button, Icon, top_bar},
};

pub struct SessionPage {
    session: SessionKey,
    navigation: Entity<Navigation>,
}

impl SessionPage {
    pub fn new(session: SessionKey, navigation: Entity<Navigation>) -> Self {
        Self { session, navigation }
    }

    pub fn session(&self) -> &SessionKey {
        &self.session
    }
}

impl Render for SessionPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.navigation.read(cx).page().name();
        let navigation = self.navigation.clone();
        let back = Button::new("back", page.clone(), move |_, _, cx| {
            navigation.update(cx, Navigation::go_back);
        })
        .icon(Icon::Back)
        .name(format!("Back to {page}"))
        .shortcut_of(GoBack)
        .quiet();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(top_bar(cx).pl(px(16.)).child(back))
    }
}
