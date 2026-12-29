use gpui_kit::{Context, IntoElement, Render, Window, div};

pub struct OverviewPage;

impl Render for OverviewPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
