use std::rc::Rc;

use gpui_kit::{
    App, Axis, ClickEvent, ElementId, Entity, FocusHandle, Hsla, InteractiveElement, IntoElement, ParentElement,
    Pixels, RenderOnce, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    div, prelude::FluentBuilder, px, relative,
};

use super::{ActiveColours, FocusRingInside, HoverText, Icon, TextStyles, roving::Roving, scroll_on_focus, size};

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

const SQUARE: Pixels = px(9.);
/// Always free before a number, so that it never touches what is beside it.
pub const GAP_BEFORE_NUMBER: Pixels = px(6.);
const CHEVRON: Pixels = px(14.);
const BAR_HEIGHT: Pixels = px(8.);
/// How the names and the bars share the room that the numbers leave.
const PARTS_OF_NAME: f32 = 7.;
const PARTS_OF_BAR: f32 = 3.;
const GAP_BEFORE_BAR: Pixels = px(8.);
/// Bars get shorter before a name of a usual length is cut.
const LEAST_NAME_BESIDE_BAR: Pixels = px(140.);

/// Rows of numbers under named columns. Rows that do something are one stop of the Tab key together, and the arrow keys
/// move between them.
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
}

pub struct Column {
    head: SharedString,
    kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Takes the rest.
    Text,
    Number(Pixels),
    Bar,
}

impl Column {
    pub fn text(head: impl Into<SharedString>) -> Self {
        Self {
            head: head.into(),
            kind: Kind::Text,
        }
    }

    pub fn number(head: impl Into<SharedString>, width: Pixels) -> Self {
        Self {
            head: head.into(),
            kind: Kind::Number(width),
        }
    }

    /// Shows the [`Row::bar`] of each row, which has no cell for it and says nothing of it.
    pub fn bar() -> Self {
        Self {
            head: SharedString::default(),
            kind: Kind::Bar,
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
        }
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
        let colours = cx.colours();
        let look = Look {
            columns: self.columns,
            edge: self.edge,
            has_code_names: self.has_code_names,
        };
        let head = look.columns.iter().enumerate().map(|(place, column)| {
            if column.kind == Kind::Bar {
                return bar_box().into_any_element();
            }
            let cell = div()
                .id(("head", place))
                .test_support()
                .role(Role::ColumnHeader)
                .aria_label(column.head.clone())
                .whitespace_nowrap()
                .child(column.head.clone());
            let cell = match column.kind {
                Kind::Number(width) => cell
                    .flex_none()
                    .w(width)
                    .text_right()
                    .label()
                    .text_color(colours.quiet_text),
                Kind::Text | Kind::Bar => name_box(cell, &look).strong(),
            };
            cell.into_any_element()
        });
        let head = div()
            .id("head")
            .role(Role::Row)
            .flex()
            .items_center()
            .h(size::TABLE_HEAD_HEIGHT)
            .px(look.edge)
            .children(head);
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
            .on_key_down(move |event, window, cx| {
                Roving::follow_key(&roving, &clickable, Axis::Vertical, event, window, cx)
            })
            .child(head)
            .children(rows)
    }
}

struct Look {
    columns: Vec<Column>,
    edge: Pixels,
    has_code_names: bool,
}

fn name_box<E: Styled>(cell: E, look: &Look) -> E {
    let has_bar = look.columns.iter().any(|column| column.kind == Kind::Bar);
    cell.flex_grow(PARTS_OF_NAME)
        .flex_shrink(1.)
        .flex_basis(px(0.))
        .min_w(if has_bar { LEAST_NAME_BESIDE_BAR } else { px(0.) })
}

fn bar_box() -> gpui_kit::Div {
    div()
        .flex_grow(PARTS_OF_BAR)
        .flex_shrink(1.)
        .flex_basis(px(0.))
        .min_w_0()
        .ml(GAP_BEFORE_BAR)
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
    let said = || look.columns.iter().filter(|column| column.kind != Kind::Bar);
    let spoken = said()
        .zip(&row.cells)
        .skip(1)
        .map(|(column, (text, _))| format!(". {}: {text}", column.head));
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
        let colour = match tone {
            Tone::Plain => colours.text,
            Tone::Quiet => colours.quiet_text,
            Tone::Failed => colours.failure_text,
        };
        let cell = div()
            .id(("cell", place))
            .test_support()
            .role(Role::Cell)
            .aria_label(text.clone())
            .text_color(colour)
            .whitespace_nowrap()
            .flex();
        let is_first = place == 0;
        let cell = match column.kind {
            Kind::Number(width) => cell
                .flex_none()
                .justify_end()
                .w(width)
                .pl(GAP_BEFORE_NUMBER)
                .tabular_figures()
                .child(div().id("text").test_support().flex_none().child(text)),
            Kind::Text | Kind::Bar => name_box(cell, look)
                .items_center()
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
                        .min_w_0()
                        .truncate()
                        .when(is_first && look.has_code_names, TextStyles::distinct_letters)
                        .child(text),
                ),
        };
        Some(cell.into_any_element())
    });
    let cells: Vec<_> = cells.collect();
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
    use gpui_kit::{
        AppContext, Bounds, Context, Render, TestAppContext, VisualTestContext, WindowOptions,
        test::{TestQueryExt, TestWindowExt},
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
