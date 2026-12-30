use gpui_kit::{Context, InteractiveElement, IntoElement, Render, ScrollHandle, Window, div};

use crate::{data::Data, ui::scroll_area};

pub struct EfficiencyPage {
    #[expect(dead_code, reason = "the page is still empty")]
    data: Data,
    scroll: ScrollHandle,
}

impl EfficiencyPage {
    pub fn new(data: Data, scroll: ScrollHandle, _: &mut Context<Self>) -> Self {
        Self { data, scroll }
    }
}

impl Render for EfficiencyPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        scroll_area(&self.scroll, div().id("efficiency-scroll"))
    }
}
