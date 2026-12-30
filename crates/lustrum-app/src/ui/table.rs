use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Axis, ClickEvent, ElementId, Entity, FocusHandle, Hsla, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderOnce, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    TestSupportExt, Window, div, prelude::FluentBuilder, px, relative,
};
use lustrum_model::Direction;

use super::{
    ActiveColours, FocusRingInside, HoverText, Icon, OrderWords, TextStyles, roving::Roving, scroll_on_focus,
    scroll_to, size,
};

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

const SQUARE: Pixels = px(9.);
/// Always free before a number, so that it never touches what is beside it.
pub const GAP_BEFORE_NUMBER: Pixels = px(6.);
const CHEVRON: Pixels = px(14.);
const ARROW: Pixels = px(11.);
const BAR_HEIGHT: Pixels = px(8.);
/// How the names and the bars share the room that the numbers leave.
const PARTS_OF_NAME: f32 = 7.;
const PARTS_OF_BAR: f32 = 3.;
const GAP_BEFORE_BAR: Pixels = px(8.);
/// Bars get shorter before a name of a usual length is cut.
const LEAST_NAME_BESIDE_BAR: Pixels = px(140.);
/// Between a text and the one before it.
const GAP_BEFORE_TEXT: Pixels = px(8.);

/// Rows of numbers under named columns. Rows that do something are one stop of the Tab key together, and the arrow keys
/// move between them. So are the heads that sort the rows.
#[derive(IntoElement)]
pub struct Table {
    id: ElementId,
    name: SharedString,
    columns: Vec<Column>,
    rows: Vec<Row>,
    footer: Option<Row>,
    scroll: ScrollHandle,
    stops: Option<Entity<Roving>>,
    edge: Pixels,
    has_code_names: bool,
    has_heads: bool,
    reveals_selected: bool,
}

pub struct Column {
    head: SharedString,
    kind: Kind,
    /// If the head is too short to be read out.
    spoken: Option<SharedString>,
    hover: Option<SharedString>,
    order_words: OrderWords,
    sorting: Option<Sorting>,
}

#[derive(Clone)]
struct Sorting {
    /// `None` if the rows are sorted by another column.
    direction: Option<Direction>,
    on_click: OnClick,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// Shares the rest with the others of its kind and the bars, by its parts of it.
    Text(f32),
    Fixed(Pixels),
    Number(Pixels),
    Bar,
}

impl Column {
    pub fn text(head: impl Into<SharedString>) -> Self {
        Self {
            head: head.into(),
            kind: Kind::Text(PARTS_OF_NAME),
            spoken: None,
            hover: None,
            order_words: OrderWords::Names,
            sorting: None,
        }
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "no page needs it yet"))]
    /// For texts that are all about as long, such as dates.
    pub fn fixed(head: impl Into<SharedString>, width: Pixels) -> Self {
        Self {
            kind: Kind::Fixed(width),
            ..Self::text(head)
        }
    }

    pub fn number(head: impl Into<SharedString>, width: Pixels) -> Self {
        Self {
            head: head.into(),
            kind: Kind::Number(width),
            spoken: None,
            hover: None,
            order_words: OrderWords::Amounts,
            sorting: None,
        }
    }

    /// Shows the [`Row::bar`] of each row, which has no cell for it and says nothing of it.
    pub fn bar() -> Self {
        Self {
            head: SharedString::default(),
            kind: Kind::Bar,
            spoken: None,
            hover: None,
            order_words: OrderWords::Amounts,
            sorting: None,
        }
    }
}

#[cfg_attr(not(test), expect(dead_code, reason = "no table can be sorted yet"))]
impl Column {
    /// Takes the place of the head for a screen reader.
    pub fn spoken(mut self, name: impl Into<SharedString>) -> Self {
        self.spoken = Some(name.into());
        self
    }

    pub fn hover_text(mut self, text: impl Into<SharedString>) -> Self {
        self.hover = Some(text.into());
        self
    }

    /// Only needed if the column has neither names nor amounts.
    pub fn order_words(mut self, words: OrderWords) -> Self {
        self.order_words = words;
        self
    }

    /// Makes the head ask for another order of the rows. `direction` is given if they are sorted by this column, which an
    /// arrow then says. The width has to have room for it.
    pub fn sortable(
        mut self,
        direction: Option<Direction>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.sorting = Some(Sorting {
            direction,
            on_click: Rc::new(on_click),
        });
        self
    }
}

impl Column {
    #[cfg_attr(not(test), expect(dead_code, reason = "no page needs it yet"))]
    /// How much a text takes of the room that is left, compared with the other texts.
    pub fn parts(mut self, parts: f32) -> Self {
        if let Kind::Text(own) = &mut self.kind {
            *own = parts;
        }
        self
    }

    fn head_id(&self) -> ElementId {
        SharedString::from(format!("head {}", self.head)).into()
    }

    fn name(&self) -> &SharedString {
        self.spoken.as_ref().unwrap_or(&self.head)
    }

    fn name_with_order(&self) -> SharedString {
        match self.sorting.as_ref().and_then(|sorting| sorting.direction) {
            Some(direction) => format!("{}, sorted, {}", self.name(), self.order_words.of(direction)).into(),
            None => self.name().clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Quiet,
    Failed,
}

pub struct Row {
    id: ElementId,
    cells: Vec<(SharedString, Tone)>,
    square: Option<Hsla>,
    bar: Option<(f32, Hsla)>,
    is_open: Option<bool>,
    is_indented: bool,
    is_selected: bool,
    beside_name: Option<SharedString>,
    details: Vec<(SharedString, SharedString)>,
    spoken: Vec<SharedString>,
    on_click: Option<OnClick>,
}

impl Row {
    /// The first cell names the row.
    pub fn new(id: impl Into<ElementId>, cells: impl IntoIterator<Item = (impl Into<SharedString>, Tone)>) -> Self {
        Self {
            id: id.into(),
            cells: cells.into_iter().map(|(text, tone)| (text.into(), tone)).collect(),
            square: None,
            bar: None,
            is_open: None,
            is_indented: false,
            is_selected: false,
            beside_name: None,
            details: Vec::new(),
            spoken: Vec::new(),
            on_click: None,
        }
    }

    pub fn square(mut self, colour: Hsla) -> Self {
        self.square = Some(colour);
        self
    }

    /// `share` is that of the longest bar, from 0 to 1.
    pub fn bar(mut self, share: f32, colour: Hsla) -> Self {
        self.bar = Some((share, colour));
        self
    }

    pub fn open(mut self, is_open: bool) -> Self {
        self.is_open = Some(is_open);
        self
    }

    pub fn indented(mut self) -> Self {
        self.is_indented = true;
        self
    }

    pub fn selected(mut self, is_selected: bool) -> Self {
        self.is_selected = is_selected;
        self
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "no page needs it yet"))]
    /// A quieter text that belongs to the name and gives way to it, from its start.
    pub fn beside_name(mut self, text: Option<impl Into<SharedString>>) -> Self {
        self.beside_name = text.map(Into::into);
        self
    }

    pub fn details(
        mut self,
        details: impl IntoIterator<Item = (impl Into<SharedString>, impl Into<SharedString>)>,
    ) -> Self {
        let details = details.into_iter();
        self.details = details.map(|(label, value)| (label.into(), value.into())).collect();
        self
    }

    /// Added to the accessible name of the row, for what is otherwise only shown on hover.
    pub fn spoken(mut self, text: impl Into<SharedString>) -> Self {
        self.spoken.push(text.into());
        self
    }

    pub fn on_click(mut self, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Rc::new(on_click));
        self
    }
}

impl Table {
    /// `scroll` is that of the page, which follows the focus.
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        columns: impl IntoIterator<Item = Column>,
        scroll: &ScrollHandle,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            columns: columns.into_iter().collect(),
            rows: Vec::new(),
            footer: None,
            scroll: scroll.clone(),
            stops: None,
            edge: size::FOCUS_RING_WIDTH,
            has_code_names: false,
            has_heads: true,
            reveals_selected: false,
        }
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "no page needs it yet"))]
    /// The heads are only read out then, with each cell.
    pub fn without_heads(mut self) -> Self {
        self.has_heads = false;
        self
    }

    #[cfg_attr(not(test), expect(dead_code, reason = "no page needs it yet"))]
    /// Scrolls the selected row into view. Only for the frame after something else has selected it.
    pub fn reveal_selected(mut self, is_wanted: bool) -> Self {
        self.reveals_selected = is_wanted;
        self
    }

    /// For rows that open a session, so that the focus can come back to them.
    #[cfg_attr(not(test), expect(dead_code, reason = "no such page is there yet"))]
    pub fn stops(mut self, stops: &Entity<Roving>) -> Self {
        self.stops = Some(stops.clone());
        self
    }

    /// How far a row reaches beyond its text on both sides, and out of the table. Never less than the focus ring needs.
    pub fn edge(mut self, edge: Pixels) -> Self {
        self.edge = edge.max(size::FOCUS_RING_WIDTH);
        self
    }

    /// For names of models or branches.
    pub fn code_names(mut self, has_code_names: bool) -> Self {
        self.has_code_names = has_code_names;
        self
    }

    pub fn rows(mut self, rows: impl IntoIterator<Item = Row>) -> Self {
        self.rows.extend(rows);
        self
    }

    pub fn footer(mut self, footer: Option<Row>) -> Self {
        self.footer = footer;
        self
    }
}

impl RenderOnce for Table {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let clickable: Vec<_> = self
            .rows
            .iter()
            .filter(|row| row.on_click.is_some())
            .map(|row| row.id.clone())
            .collect();
        let roving = Roving::of_kept(self.stops, self.id.clone(), &clickable, window, cx);
        let look = Look {
            columns: self.columns,
            edge: self.edge,
            has_code_names: self.has_code_names,
            reveals_selected: self.reveals_selected,
        };
        let sortable = look.columns.iter().filter(|column| column.sorting.is_some());
        let sortable: Vec<_> = sortable.map(Column::head_id).collect();
        let head_stops = Roving::of((self.id.clone(), "heads").into(), &sortable, window, cx);
        let heads: Vec<_> = look
            .columns
            .iter()
            .enumerate()
            .map(|(place, column)| {
                let stop = head_stops.read(cx).stop(&column.head_id());
                head_cell((place, column), &look, stop, &self.scroll, window, cx)
            })
            .collect();
        let head = self.has_heads.then(|| {
            div()
                .id("head")
                .role(Role::Row)
                .flex()
                .items_center()
                .h(size::TABLE_HEAD_HEIGHT)
                .px(look.edge)
                .on_key_down(move |event, window, cx| {
                    Roving::follow_key(&head_stops, &sortable, Axis::Horizontal, event, window, cx)
                })
                .children(heads)
        });
        let rows: Vec<_> = self
            .rows
            .into_iter()
            .chain(self.footer)
            .map(|row| {
                let stop = roving.read(cx).stop(&row.id);
                row_element(row, &look, stop, &self.scroll, window, cx)
            })
            .collect();
        div()
            .id(self.id)
            .test_support()
            .role(Role::Table)
            .aria_label(self.name)
            .flex()
            .flex_col()
            .mx(-look.edge)
            .children(head)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .on_key_down(move |event, window, cx| {
                        Roving::follow_key(&roving, &clickable, Axis::Vertical, event, window, cx)
                    })
                    .children(rows),
            )
    }
}

struct Look {
    columns: Vec<Column>,
    edge: Pixels,
    has_code_names: bool,
    reveals_selected: bool,
}

fn text_box<E: Styled>(cell: E, (place, parts): (usize, f32), look: &Look) -> E {
    let has_bar = look.columns.iter().any(|column| column.kind == Kind::Bar);
    cell.flex_grow(parts)
        .flex_shrink(1.)
        .flex_basis(px(0.))
        .min_w(if has_bar { LEAST_NAME_BESIDE_BAR } else { px(0.) })
        .pl(gap_before_text(place))
}

fn fixed_box<E: Styled>(cell: E, (place, width): (usize, Pixels)) -> E {
    cell.flex_none().w(width).pl(gap_before_text(place))
}

fn gap_before_text(place: usize) -> Pixels {
    if place == 0 { px(0.) } else { GAP_BEFORE_TEXT }
}

fn bar_box() -> gpui_kit::Div {
    div()
        .flex_grow(PARTS_OF_BAR)
        .flex_shrink(1.)
        .flex_basis(px(0.))
        .min_w_0()
        .ml(GAP_BEFORE_BAR)
}

fn head_cell(
    (place, column): (usize, &Column),
    look: &Look,
    stop: Option<FocusHandle>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if column.kind == Kind::Bar {
        return bar_box().into_any_element();
    }
    let colours = cx.colours();
    let direction = column.sorting.as_ref().and_then(|sorting| sorting.direction);
    let cell = div()
        .id(column.head_id())
        .test_support()
        .role(Role::ColumnHeader)
        .aria_label(column.name_with_order())
        .flex()
        .items_center()
        .gap(px(2.))
        .h_full()
        .whitespace_nowrap()
        .when_some(column.hover.clone(), HoverText::hover_text)
        .child(
            div()
                .min_w_0()
                .truncate()
                // Aligned by itself, because the box around a text is rounded up.
                .when(matches!(column.kind, Kind::Number(_)), |text| {
                    text.flex_1().text_right()
                })
                .child(column.head.clone()),
        )
        .children(direction.map(|direction| {
            let arrow = match direction {
                Direction::Ascending => Icon::More,
                Direction::Descending => Icon::Less,
            };
            arrow.with_size(ARROW).flex_none()
        }));
    let cell = match column.kind {
        Kind::Number(width) => cell
            .flex_none()
            .justify_end()
            .w(width)
            .label()
            .when(direction.is_none(), |cell| cell.text_color(colours.quiet_text))
            .when(direction.is_some(), TextStyles::strong),
        Kind::Text(parts) => text_box(cell, (place, parts), look).strong(),
        Kind::Fixed(width) => fixed_box(cell, (place, width)).strong(),
        Kind::Bar => cell,
    };
    let (Some(Sorting { on_click, .. }), Some(stop)) = (column.sorting.clone(), stop) else {
        return cell.into_any_element();
    };
    let has_ring = stop.is_focused(window) && window.last_input_was_keyboard();
    // Past the text only, on the side where the neighbour leaves room.
    let (past_left, past_right) = match column.kind {
        Kind::Number(_) => (px(2.), px(-4.)),
        Kind::Text(_) | Kind::Fixed(_) | Kind::Bar => (px(-4.), px(4.)),
    };
    let ring = has_ring.then(|| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(past_left)
            .right(past_right)
            .rounded(px(4.))
            .border(size::FOCUS_RING_WIDTH)
            .border_color(colours.accent)
    });
    cell.relative()
        .cursor_pointer()
        .track_focus(&stop)
        .hover(|style| style.bg(colours.hover))
        .on_click(move |click, window, cx| on_click(click, window, cx))
        .children(ring)
        .child(scroll_on_focus(&stop, scroll, window, cx))
        .into_any_element()
}

fn row_element(
    row: Row,
    look: &Look,
    stop: Option<FocusHandle>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let title = row.cells.first().map(|(text, _)| text.clone()).unwrap_or_default();
    let title = match &row.beside_name {
        Some(beside) => SharedString::from(format!("{title}, {beside}")),
        None => title,
    };
    let said = || look.columns.iter().filter(|column| column.kind != Kind::Bar);
    let spoken = said()
        .zip(&row.cells)
        .skip(1)
        .filter(|(_, (text, _))| !text.is_empty())
        .map(|(column, (text, _))| format!(". {}: {text}", column.name()));
    let notes = row.spoken.iter().map(|text| format!(". {text}"));
    let name = [title.to_string()].into_iter().chain(spoken).chain(notes);
    let name: SharedString = name.collect::<String>().into();
    let mut texts = row.cells.into_iter().enumerate();
    let cells = look.columns.iter().filter_map(|column| {
        if column.kind == Kind::Bar {
            let bar = row.bar.map(|(share, colour)| {
                div()
                    .h(BAR_HEIGHT)
                    .w(relative(share.clamp(0., 1.)))
                    .min_w(px(1.))
                    .rounded_r(px(3.))
                    .bg(colour)
            });
            return Some(bar_box().children(bar).into_any_element());
        }
        let (place, (text, tone)) = texts.next()?;
        let is_first = place == 0;
        let beside = row.beside_name.clone().filter(|_| is_first);
        let colour = match tone {
            Tone::Plain => colours.text,
            Tone::Quiet => colours.quiet_text,
            Tone::Failed => colours.failure_text,
        };
        let cell = div()
            .id(("cell", place))
            .test_support()
            .role(Role::Cell)
            .aria_label(if is_first { title.clone() } else { text.clone() })
            .text_color(colour)
            .whitespace_nowrap()
            .flex();
        let cell = match column.kind {
            Kind::Number(width) => cell
                .flex_none()
                .justify_end()
                .w(width)
                .pl(GAP_BEFORE_NUMBER)
                .tabular_figures()
                .child(div().id("text").test_support().flex_none().child(text)),
            Kind::Fixed(width) => {
                fixed_box(cell, (place, width)).child(div().min_w_0().truncate().tabular_figures().child(text))
            }
            Kind::Bar => cell,
            Kind::Text(parts) => text_box(cell, (place, parts), look)
                .items_center()
                .when(beside.is_some(), |cell| cell.overflow_hidden())
                .gap(px(5.))
                .when(is_first && row.is_indented, |cell| cell.pl(SQUARE + px(5.)))
                .when_some(row.is_open.filter(|_| is_first), |cell, is_open| {
                    let chevron = if is_open { Icon::Expanded } else { Icon::Forward };
                    cell.child(chevron.with_size(CHEVRON).text_color(colours.quiet_text))
                })
                .when_some(row.square.filter(|_| is_first), |cell, colour| {
                    cell.child(div().flex_none().size(SQUARE).rounded(px(2.)).bg(colour))
                })
                .child(
                    div()
                        .map(|name| match beside {
                            Some(_) => name.flex_none().max_w_full(),
                            None => name.min_w_0(),
                        })
                        .truncate()
                        .when(is_first && look.has_code_names, TextStyles::distinct_letters)
                        .child(text),
                )
                .children(beside.map(|beside| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_ellipsis_start()
                        .label()
                        .text_color(colours.quiet_text)
                        .child(beside)
                })),
        };
        Some(cell.into_any_element())
    });
    let cells: Vec<_> = cells.collect();
    let revealed = (row.is_selected && look.reveals_selected).then(|| scroll_to(scroll));
    let element = div()
        .id(row.id)
        .test_support()
        .role(Role::Row)
        .aria_label(name)
        .relative()
        .flex()
        .items_center()
        .h(size::TABLE_ROW_HEIGHT)
        .rounded(px(4.))
        .when(row.is_selected, |row| row.aria_selected(true).bg(colours.accent_tint))
        .when_some(row.is_open, |row, is_open| row.aria_expanded(is_open))
        .children(cells)
        .children(revealed)
        .when(!row.details.is_empty(), |element| {
            element.hover_details(title, row.details)
        });
    match (row.on_click, stop) {
        (Some(on_click), Some(handle)) => element
            .track_focus(&handle)
            .focus_ring_inside(cx)
            .px(look.edge - size::FOCUS_RING_WIDTH)
            .cursor_pointer()
            .when(!row.is_selected, |element| {
                element.hover(|style| style.bg(colours.hover))
            })
            .on_click(move |click, window, cx| on_click(click, window, cx))
            .child(scroll_on_focus(&handle, scroll, window, cx)),
        _ => element.px(look.edge),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui_kit::{
        AppContext, Bounds, Context, Point, Render, TestAppContext, VisualTestContext, WindowOptions,
        test::{TestEventExt, TestQueryExt, TestWindowExt},
    };

    use super::*;

    const EDGE: Pixels = px(6.);

    struct Harbours {
        scroll: ScrollHandle,
    }

    impl Render for Harbours {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let columns = [Column::text("Harbour"), Column::bar(), Column::number("Boats", px(60.))];
            let slate = cx.colours().slate;
            let rows = [("north", "8", 1.), ("south", "4", 0.5)].map(|(name, boats, share)| {
                Row::new(name, [(name, Tone::Plain), (boats, Tone::Quiet)])
                    .bar(share, slate)
                    .on_click(|_, _, _| {})
            });
            let table = Table::new("harbours", "Harbours", columns, &self.scroll)
                .edge(EDGE)
                .rows(rows);
            div().size_full().px(px(20.)).child(table)
        }
    }

    /// Sorts its rows as a page would.
    struct Fleets {
        scroll: ScrollHandle,
        order: (&'static str, Direction),
    }

    impl Render for Fleets {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (by, direction) = self.order;
            let sortable = |name: &'static str, column: Column, cx: &mut Context<Self>| {
                let sort = cx.listener(move |fleets: &mut Self, _, _, cx| {
                    let direction = match fleets.order {
                        (by, Direction::Descending) if by == name => Direction::Ascending,
                        _ => Direction::Descending,
                    };
                    fleets.order = (name, direction);
                    cx.notify();
                });
                column.sortable((by == name).then_some(direction), sort)
            };
            let voyage = Column::number("Trip*", px(60.))
                .spoken("Longest trip")
                .hover_text("With the way back");
            let columns = [
                sortable("Harbour", Column::text("Harbour"), cx),
                Column::number("Depth", px(60.)),
                sortable("Trip", voyage.order_words(OrderWords::Durations), cx),
                sortable("Boats", Column::number("Boats", px(60.)), cx),
            ];
            let mut rows = [("east", 2), ("north", 8), ("south", 4)];
            rows.sort_by(|one, other| {
                let order = if by == "Boats" {
                    one.1.cmp(&other.1)
                } else {
                    one.0.cmp(other.0)
                };
                if direction == Direction::Ascending {
                    order
                } else {
                    order.reverse()
                }
            });
            let rows = rows.map(|(name, boats)| {
                let cells = [name.to_owned(), "9".to_owned(), "3h".to_owned(), boats.to_string()];
                Row::new(name, cells.map(|cell| (cell, Tone::Plain))).on_click(|_, _, _| {})
            });
            let table = Table::new("fleets", "Fleets", columns, &self.scroll).rows(rows);
            div().size_full().px(px(20.)).child(table)
        }
    }

    async fn open_fleets(cx: &mut TestAppContext) -> crate::test_app::App {
        let mut app = crate::test_app::App::open(cx).await;
        app.show_as_overview(|_| Fleets {
            scroll: ScrollHandle::new(),
            order: ("Boats", Direction::Descending),
        });
        app
    }

    fn heads(app: &mut crate::test_app::App) -> Vec<String> {
        app.names_of(Role::ColumnHeader, |_| true)
    }

    fn first_row(app: &mut crate::test_app::App) -> String {
        app.cx.update(|window, _| {
            let rows = window.find_all_by_role(Role::Row);
            let named = rows
                .iter()
                .filter(|row| row.label().is_some_and(|name| name.contains("Boats: ")));
            let first = named.min_by_key(|row| row.bounds().top());
            first.and_then(|row| row.label().map(str::to_owned)).unwrap_or_default()
        })
    }

    #[gpui_kit::test]
    async fn a_click_on_a_head_sorts_and_the_head_says_so(cx: &mut TestAppContext) {
        let mut app = open_fleets(cx).await;
        assert_eq!(
            heads(&mut app),
            ["Harbour", "Depth", "Longest trip", "Boats, sorted, highest first"]
        );
        assert_eq!(first_row(&mut app), "north. Depth: 9. Longest trip: 3h. Boats: 8");

        app.click("Boats, sorted, highest first");
        assert_eq!(
            heads(&mut app),
            ["Harbour", "Depth", "Longest trip", "Boats, sorted, lowest first"]
        );
        assert_eq!(first_row(&mut app), "east. Depth: 9. Longest trip: 3h. Boats: 2");

        app.click("Harbour");
        assert_eq!(
            heads(&mut app),
            ["Harbour, sorted, Z to A", "Depth", "Longest trip", "Boats"]
        );
        app.click("Harbour, sorted, Z to A");
        assert_eq!(
            heads(&mut app),
            ["Harbour, sorted, A to Z", "Depth", "Longest trip", "Boats"]
        );

        app.click("Longest trip");
        assert_eq!(heads(&mut app)[2], "Longest trip, sorted, longest first");
        app.click("Harbour");

        app.click("Depth");
        assert_eq!(heads(&mut app)[0], "Harbour, sorted, Z to A");
    }

    #[gpui_kit::test]
    async fn a_head_explains_itself_on_hover(cx: &mut TestAppContext) {
        let mut app = open_fleets(cx).await;
        let trip = app
            .cx
            .update(|window, _| window.find_by_label("Longest trip").bounds().center());
        for position in [Point::default(), trip] {
            app.cx.update(|window, cx| window.pointer_move(position, None, cx));
            app.pass(Duration::from_secs(1));
        }
        assert_eq!(app.names_of(Role::Tooltip, |_| true), ["With the way back"]);
    }

    #[gpui_kit::test]
    async fn the_heads_are_one_stop_of_the_keyboard_and_the_rows_another(cx: &mut TestAppContext) {
        let mut app = open_fleets(cx).await;
        app.tab_to("Harbour");
        assert!(app.shows_focus());
        app.press("right");
        assert_eq!(app.focused().as_deref(), Some("Longest trip"));
        app.press("right");
        assert_eq!(app.focused().as_deref(), Some("Boats, sorted, highest first"));

        app.press("enter");
        assert_eq!(app.focused().as_deref(), Some("Boats, sorted, lowest first"));
        app.press("down");
        assert_eq!(app.focused().as_deref(), Some("Boats, sorted, lowest first"));

        app.press("tab");
        app.press("down");
        let row = app.focused();
        assert!(row.as_ref().is_some_and(|row| row.contains("Boats: ")), "{row:?}");
        app.press("shift-tab");
        app.press("space");
        assert_eq!(app.focused().as_deref(), Some("Boats, sorted, highest first"));
        app.press("tab");
        assert_eq!(app.focused(), row, "the focus goes with its row");
    }

    /// Underlined, because a line is as long as the text above it.
    struct Underlined {
        scroll: ScrollHandle,
    }

    const NUMBERS: [&str; 6] = ["Calls", "Failed", "p50", "Total time", "Results", "Cost"];

    impl Render for Underlined {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let columns = NUMBERS.map(|head| Column::number(head, px(77.)));
            let columns = [Column::text("Tool")].into_iter().chain(columns);
            let row = Row::new(
                "row",
                [("Read", Tone::Plain)].into_iter().chain([("0", Tone::Plain); 6]),
            );
            let table = Table::new("tools", "Tools", columns, &self.scroll).rows([row]);
            div().size_full().px(px(20.)).underline().child(table)
        }
    }

    #[gpui_kit::test]
    async fn the_heads_of_numbers_end_where_the_numbers_do(cx: &mut TestAppContext) {
        let mut app = crate::test_app::App::open(cx).await;
        app.show_as_overview(|_| Underlined {
            scroll: ScrollHandle::new(),
        });
        for scale in [1., 1.25, 1.5, 2.] {
            app.cx.simulate_scale_factor_change(scale);
            app.draw();
            let ends = app.cx.update(|window, _| {
                let lines = window.painted_underlines();
                let ends = lines.iter().map(|line| line.bounds.right().0);
                ends.collect::<Vec<_>>()
            });
            let (heads, numbers) = ends.split_at(1 + NUMBERS.len());
            assert_eq!(heads, numbers, "at a scale of {scale}");
        }
    }

    /// Underlined, because a line is as long as the text above it.
    struct Moorings {
        scroll: ScrollHandle,
        width: Pixels,
    }

    impl Render for Moorings {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let columns = [Column::text("Boat"), Column::number("Days", px(60.))];
            let cells = [("Kittiwake", Tone::Plain), ("8", Tone::Plain)];
            let row = Row::new("row", cells).beside_name(Some("at the far end of the northern pier"));
            let table = Table::new("moorings", "Moorings", columns, &self.scroll)
                .without_heads()
                .rows([row]);
            div().w(self.width).px(px(20.)).underline().child(table)
        }
    }

    #[gpui_kit::test]
    async fn the_text_beside_a_name_gives_way_to_it(cx: &mut TestAppContext) {
        let mut app = crate::test_app::App::open(cx).await;
        let mut lengths = |width: f32| {
            app.show_as_overview(|_| Moorings {
                scroll: ScrollHandle::new(),
                width: px(width),
            });
            assert_eq!(
                app.names_of(Role::Row, |_| true),
                ["Kittiwake, at the far end of the northern pier. Days: 8"]
            );
            app.cx.update(|window, _| {
                let lines = window.painted_underlines();
                lines.iter().map(|line| line.bounds.size.width.0).collect::<Vec<_>>()
            })
        };
        let [name, beside, _] = lengths(600.)[..] else {
            panic!("there are three texts")
        };
        let [name_with_less_room, beside_with_less_room, _] = lengths(260.)[..] else {
            panic!("there are three texts")
        };
        assert_eq!(name, name_with_less_room);
        assert!(beside_with_less_room < beside, "{beside_with_less_room} {beside}");
    }

    /// The last of many rows is selected.
    struct Voyages {
        scroll: ScrollHandle,
        reveals: bool,
    }

    impl Render for Voyages {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let columns = [
                Column::fixed("Left", px(90.)),
                Column::text("Boat").parts(1.),
                Column::text("Port").parts(2.),
            ];
            let rows = (0..80).map(|number| {
                let port = if number == 0 { "" } else { "Whitby" };
                let cells = [format!("Day {number}"), "Kittiwake".to_owned(), port.to_owned()];
                Row::new(("row", number as usize), cells.map(|cell| (cell, Tone::Plain))).selected(number == 79)
            });
            let table = Table::new("voyages", "Voyages", columns, &self.scroll)
                .without_heads()
                .reveal_selected(self.reveals)
                .rows(rows);
            super::super::scroll_area(&self.scroll, div().id("scrolled").child(table))
        }
    }

    #[gpui_kit::test]
    async fn texts_share_the_room_by_their_parts_and_heads_are_only_read_out(cx: &mut TestAppContext) {
        let mut app = crate::test_app::App::open(cx).await;
        app.show_as_overview(|_| Voyages {
            scroll: ScrollHandle::new(),
            reveals: false,
        });
        assert!(heads(&mut app).is_empty());
        let rows = app.names_of(Role::Row, |_| true);
        assert_eq!(
            rows[..2],
            ["Day 0. Boat: Kittiwake", "Day 1. Boat: Kittiwake. Port: Whitby"]
        );
        let widths = app.cx.update(|window, _| {
            let cells = window.find_all_by_role(Role::Cell);
            let widths = cells.iter().take(3).map(|cell| cell.bounds().size.width);
            widths.collect::<Vec<_>>()
        });
        assert_eq!(widths[0], px(90.));
        let [boat, port] = [widths[1], widths[2]].map(|width| width - GAP_BEFORE_TEXT);
        assert!((boat * 2. - port).abs() <= px(1.), "{widths:?}");
    }

    #[gpui_kit::test]
    async fn the_selected_row_comes_into_view_only_if_that_is_wanted(cx: &mut TestAppContext) {
        let mut app = crate::test_app::App::open(cx).await;
        for reveals in [false, true] {
            let scroll = ScrollHandle::new();
            app.show_as_overview(|_| Voyages {
                scroll: scroll.clone(),
                reveals,
            });
            app.draw();
            assert_eq!(scroll.offset().y < px(0.), reveals);
        }
    }

    #[gpui_kit::test]
    async fn bars_are_as_long_as_their_shares_and_rows_reach_beyond_the_text(cx: &mut TestAppContext) {
        cx.update(crate::init);
        let opening = cx.update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                cx.new(|_| Harbours {
                    scroll: ScrollHandle::new(),
                })
            })
        });
        let (window, _) = opening.await.expect("the window opens");
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.update(|window, cx| {
            window.render_frame(cx);
            let slate = cx.colours().slate;
            let scale = window.scale_factor();
            let mut bars: Vec<Bounds<f32>> = window
                .painted_quads()
                .iter()
                .filter(|quad| quad.background == slate.into())
                .map(|quad| quad.bounds.map(|side| side.0 / scale))
                .collect();
            bars.dedup();
            assert_eq!(bars.len(), 2, "{bars:?}");
            assert!((bars[0].size.width - 2. * bars[1].size.width).abs() <= 1., "{bars:?}");
            assert_eq!(bars[0].origin.x, bars[1].origin.x);

            let row = window.find_by_label("north. Boats: 8").bounds();
            assert_eq!(row.left(), px(20.) - EDGE);
            assert_eq!(row.right(), window.viewport_size().width - px(20.) + EDGE);
        });
    }
}
