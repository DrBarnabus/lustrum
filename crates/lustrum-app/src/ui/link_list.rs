use std::rc::Rc;

use gpui_kit::{
    App, Axis, ClickEvent, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, div, px,
};

use super::{ActiveColours, FocusRingInside, HoverText, TextStyles, roving::Roving, scroll_on_focus, size};

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Sentences that each lead somewhere, with a second line. They are one stop of the Tab key together, and the arrow keys
/// move between them.
#[derive(IntoElement)]
pub struct LinkList {
    id: ElementId,
    name: SharedString,
    links: Vec<Link>,
    scroll: ScrollHandle,
    stops: Option<Entity<Roving>>,
}

pub struct Link {
    id: ElementId,
    title: SharedString,
    detail: SharedString,
    hover: SharedString,
    on_click: OnClick,
}

impl Link {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
        hover: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            detail: detail.into(),
            hover: hover.into(),
            on_click: Rc::new(on_click),
        }
    }
}

impl LinkList {
    /// `scroll` is that of the page, which follows the focus.
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        links: impl IntoIterator<Item = Link>,
        scroll: &ScrollHandle,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            links: links.into_iter().collect(),
            scroll: scroll.clone(),
            stops: None,
        }
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "no such page is there yet"))]
    pub fn stops(mut self, stops: &Entity<Roving>) -> Self {
        self.stops = Some(stops.clone());
        self
    }
}

impl RenderOnce for LinkList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let rows: Vec<_> = self.links.iter().map(|link| link.id.clone()).collect();
        let roving = Roving::of_kept(self.stops, self.id.clone(), &rows, window, cx);
        let colours = cx.colours();
        let links: Vec<_> = self
            .links
            .into_iter()
            .enumerate()
            .filter_map(|(place, link)| {
                let handle = roving.read(cx).stop(&link.id)?;
                let on_click = link.on_click;
                let element = div()
                    .id(link.id)
                    .test_support()
                    .role(Role::Button)
                    .aria_label(format!("{}. {}. {}", link.title, link.detail, link.hover))
                    .relative()
                    .flex()
                    .flex_col()
                    .py(px(4.) - size::FOCUS_RING_WIDTH)
                    .rounded(px(4.))
                    .cursor_pointer()
                    .track_focus(&handle)
                    .focus_ring_inside(cx)
                    .hover(|style| style.bg(colours.hover))
                    .hover_text(link.hover)
                    .on_click(move |click, window, cx| on_click(click, window, cx))
                    .child(div().child(link.title))
                    .child(div().label().text_color(colours.quiet_text).child(link.detail))
                    .child(scroll_on_focus(&handle, &self.scroll, window, cx));
                Some(div().id(("item", place)).role(Role::ListItem).child(element))
            })
            .collect();
        div()
            .id(self.id)
            .role(Role::List)
            .aria_label(self.name)
            .flex()
            .flex_col()
            // The focus ring takes this much from every row, whose text lines up with what is above the list.
            .mx(-size::FOCUS_RING_WIDTH)
            .on_key_down(move |event, window, cx| Roving::follow_key(&roving, &rows, Axis::Vertical, event, window, cx))
            .children(links)
    }
}
