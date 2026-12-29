use gpui_kit::{Context, IntoElement, Render, Window, div};

pub struct SessionsPage;

impl Render for SessionsPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
