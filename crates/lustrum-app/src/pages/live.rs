use gpui_kit::{Context, InteractiveElement, IntoElement, Render, ScrollHandle, Window, div};

use crate::{data::Data, ui::scroll_area};

pub struct LivePage {
    #[expect(dead_code, reason = "the page is still empty")]
    data: Data,
    scroll: ScrollHandle,
}

impl LivePage {
    pub fn new(data: Data, scroll: ScrollHandle, _: &mut Context<Self>) -> Self {
        Self { data, scroll }
    }
}

impl Render for LivePage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        scroll_area(&self.scroll, div().id("live-scroll"))
    }
}
