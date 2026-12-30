use std::rc::Rc;

use gpui_kit::{
    App, Axis, ClickEvent, ElementId, Entity, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, div,
    prelude::FluentBuilder, px,
};

use super::{ActiveColours, Colours, FocusRingInside, HoverText, TextStyles, roving::Roving, scroll_on_focus, size};

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

const GAP_AFTER_NAME: Pixels = px(8.);
const GAP_BEFORE_AMOUNT: Pixels = px(16.);
/// How much more readily the name of the second line gives way than the place, because it is the longer one.
const NAME_GIVES_WAY: f32 = 1_000.;
/// A name of more letters than these is cut, but not to less than this.
const SHORT_NAME: usize = 12;
const LEAST_OF_NAME: Pixels = px(72.);

/// Sentences that each lead somewhere, with a second line. They are one stop of the Tab key together, and the arrow keys
/// move between them.
#[derive(IntoElement)]
pub struct LinkList {
    id: ElementId,
    name: SharedString,
    links: Vec<Link>,
    scroll: ScrollHandle,
    stops: Option<Entity<Roving>>,
    lines: Option<Lines>,
}

#[derive(Debug, Clone, Copy)]
struct Lines {
    height: Pixels,
    /// How far each reaches beyond its text on both sides, and out of the list.
    edge: Pixels,
}

pub struct Link {
    id: ElementId,
    title: SharedString,
    detail: SharedString,
    hover: SharedString,
    about: Option<SharedString>,
    place: Option<SharedString>,
    amount: Option<Amount>,
    details: Vec<(SharedString, SharedString)>,
    on_click: OnClick,
}

/// A number at the end of a link, with quiet words before it.
#[derive(Clone)]
pub struct Amount {
    pub before: SharedString,
    pub number: SharedString,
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
            about: None,
            place: None,
            amount: None,
            details: Vec::new(),
            on_click: Rc::new(on_click),
        }
    }

    /// The name of what it is about, which begins the second line.
    pub fn about(mut self, name: impl Into<SharedString>) -> Self {
        self.about = Some(name.into());
        self
    }

    /// The name of where it is, which the detail follows. The names are cut before the detail, with its times and numbers.
    pub fn place(mut self, name: Option<SharedString>) -> Self {
        self.place = name;
        self
    }

    pub fn amount(mut self, amount: Option<Amount>) -> Self {
        self.amount = amount;
        self
    }

    /// Shown on hover in place of the text for it, which is still read out. The whole title is above them.
    pub fn details(
        mut self,
        details: impl IntoIterator<Item = (impl Into<SharedString>, impl Into<SharedString>)>,
    ) -> Self {
        let details = details.into_iter();
        self.details = details.map(|(label, value)| (label.into(), value.into())).collect();
        self
    }

    fn name(&self) -> String {
        let amount = self
            .amount
            .as_ref()
            .map(|amount| format!("{}{}", amount.before, amount.number));
        let detail = match &self.place {
            Some(place) => format!("{place}, {}", self.detail),
            None => self.detail.to_string(),
        };
        let parts = [
            Some(self.title.to_string()),
            self.about.as_ref().map(ToString::to_string),
        ];
        let rest = [Some(detail), amount, Some(self.hover.to_string())];
        let parts: Vec<_> = parts.into_iter().chain(rest).flatten().collect();
        parts.join(". ")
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
            lines: None,
        }
    }

    /// For links that open a session, so that the focus can come back to them.
    pub fn stops(mut self, stops: &Entity<Roving>) -> Self {
        self.stops = Some(stops.clone());
        self
    }

    /// Gives every link this height, and cuts its texts to one line each. Each reaches as far as `edge` beyond its text.
    pub fn lines(mut self, height: Pixels, edge: Pixels) -> Self {
        self.lines = Some(Lines { height, edge });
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
            .filter_map(|link| {
                let handle = roving.read(cx).stop(&link.id)?;
                let item: ElementId = (link.id.clone(), "item").into();
                let name = link.name();
                let on_click = link.on_click.clone();
                let element = div()
                    .id(link.id.clone())
                    .test_support()
                    .role(Role::Button)
                    .aria_label(name)
                    .relative()
                    .flex()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .track_focus(&handle)
                    .focus_ring_inside(cx)
                    .hover(|style| style.bg(colours.hover))
                    .map(|element| {
                        if link.details.is_empty() {
                            element.hover_text(link.hover.clone())
                        } else {
                            element.hover_details(link.title.clone(), link.details.clone())
                        }
                    })
                    .on_click(move |click, window, cx| on_click(click, window, cx));
                let element = match self.lines {
                    Some(lines) => in_lines(element, link, lines, colours),
                    None => element
                        .flex_col()
                        .py(px(4.) - size::FOCUS_RING_WIDTH)
                        .child(div().child(link.title))
                        .child(div().label().text_color(colours.quiet_text).child(link.detail)),
                };
                let element = element.child(scroll_on_focus(&handle, &self.scroll, window, cx));
                Some(div().id(item).role(Role::ListItem).child(element))
            })
            .collect();
        let edge = self.lines.map_or(size::FOCUS_RING_WIDTH, |lines| lines.edge);
        div()
            .id(self.id)
            .role(Role::List)
            .aria_label(self.name)
            .flex()
            .flex_col()
            // What a row has beside its text, which lines up with what is above the list.
            .mx(-edge)
            .on_key_down(move |event, window, cx| Roving::follow_key(&roving, &rows, Axis::Vertical, event, window, cx))
            .children(links)
    }
}

fn in_lines<E: ParentElement + Styled>(element: E, link: Link, lines: Lines, colours: &Colours) -> E {
    let about = link.about.map(|about| {
        let is_short = about.chars().count() <= SHORT_NAME;
        div()
            .map(|name| match is_short {
                true => name.flex_none(),
                false => name.flex_shrink(NAME_GIVES_WAY).min_w(LEAST_OF_NAME),
            })
            .mr(GAP_AFTER_NAME)
            .truncate()
            .child(about)
    });
    let detail = match &link.place {
        Some(_) => format!(", {}", link.detail).into(),
        None => link.detail,
    };
    let place = link
        .place
        .map(|place| div().min_w_0().truncate().text_color(colours.quiet_text).child(place));
    let second = div()
        .flex()
        .overflow_hidden()
        .label()
        .children(about)
        .children(place)
        .child(
            div()
                .id("detail")
                .test_support()
                .flex_none()
                .whitespace_nowrap()
                .text_color(colours.quiet_text)
                .child(detail),
        );
    let amount = link.amount.map(|Amount { before, number }| {
        div()
            .flex()
            .flex_none()
            .whitespace_nowrap()
            .pl(GAP_BEFORE_AMOUNT)
            .child(div().text_color(colours.quiet_text).child(before))
            .child(div().tabular_figures().child(number))
    });
    element
        .items_center()
        .h(lines.height)
        .px(lines.edge - size::FOCUS_RING_WIDTH)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(link.title))
                .child(second),
        )
        .children(amount)
}
