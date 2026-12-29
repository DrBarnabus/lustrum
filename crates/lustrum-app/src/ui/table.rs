use std::rc::Rc;

use gpui_kit::{
    App, ClickEvent, ElementId, FocusHandle, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, div,
    prelude::FluentBuilder, px,
};

use super::{ActiveColours, FocusRingInside, HoverText, Icon, TextStyles, roving::Roving, scroll_on_focus, size};

type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

const SQUARE: Pixels = px(9.);
/// Always free before a number, so that it never touches what is beside it.
pub const GAP_BEFORE_NUMBER: Pixels = px(6.);
const CHEVRON: Pixels = px(14.);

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
}

pub struct Column {
    head: SharedString,
    /// Of a column of numbers. The one without takes the rest.
    width: Option<Pixels>,
}

impl Column {
    pub fn text(head: impl Into<SharedString>) -> Self {
        Self {
            head: head.into(),
            width: None,
        }
    }

    pub fn number(head: impl Into<SharedString>, width: Pixels) -> Self {
        Self {
            head: head.into(),
            width: Some(width),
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

    pub fn details(mut self, details: Vec<(SharedString, SharedString)>) -> Self {
        self.details = details;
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
        }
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
        let roving = Roving::of(self.id.clone(), &clickable, window, cx);
        let colours = cx.colours();
        let columns = self.columns;
        let head = columns.iter().enumerate().map(|(place, column)| {
            let cell = div()
                .id(("head", place))
                .role(Role::ColumnHeader)
                .aria_label(column.head.clone())
                .whitespace_nowrap()
                .child(column.head.clone());
            match column.width {
                None => cell.flex_1().min_w_0().strong().pl(px(2.)),
                Some(width) => cell
                    .flex_none()
                    .w(width)
                    .text_right()
                    .label()
                    .text_color(colours.quiet_text),
            }
        });
        let head = div()
            .id("head")
            .role(Role::Row)
            .flex()
            .items_center()
            .h(size::TABLE_HEAD_HEIGHT)
            .pr(px(2.))
            .children(head);
        let rows: Vec<_> = self
            .rows
            .into_iter()
            .chain(self.footer)
            .map(|row| {
                let stop = roving.read(cx).stop(&row.id);
                row_element(row, &columns, stop, &self.scroll, window, cx)
            })
            .collect();
        div()
            .id(self.id)
            .test_support()
            .role(Role::Table)
            .aria_label(self.name)
            .flex()
            .flex_col()
            .mx(-px(2.))
            .on_key_down(move |event, window, cx| Roving::follow_key(&roving, &clickable, event, window, cx))
            .child(head)
            .children(rows)
    }
}

fn row_element(
    row: Row,
    columns: &[Column],
    stop: Option<FocusHandle>,
    scroll: &ScrollHandle,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let title = row.cells.first().map(|(text, _)| text.clone()).unwrap_or_default();
    let spoken = columns
        .iter()
        .zip(&row.cells)
        .skip(1)
        .map(|(column, (text, _))| format!(". {}: {text}", column.head));
    let notes = row.spoken.iter().map(|text| format!(". {text}"));
    let name = [title.to_string()].into_iter().chain(spoken).chain(notes);
    let name: SharedString = name.collect::<String>().into();
    let cells = columns
        .iter()
        .zip(row.cells)
        .enumerate()
        .map(|(place, (column, (text, tone)))| {
            let colour = match tone {
                Tone::Plain => colours.text,
                Tone::Quiet => colours.quiet_text,
                Tone::Failed => colours.failure_text,
            };
            let cell = div()
                .id(("cell", place))
                .role(Role::Cell)
                .aria_label(text.clone())
                .text_color(colour)
                .whitespace_nowrap();
            let is_first = place == 0;
            match column.width {
                Some(width) => cell
                    .test_support()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .w(width)
                    .pl(GAP_BEFORE_NUMBER)
                    .tabular_figures()
                    .child(div().id("text").test_support().flex_none().child(text)),
                None => cell
                    .test_support()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(5.))
                    .min_w_0()
                    .when(is_first && row.is_indented, |cell| cell.pl(SQUARE + px(5.)))
                    .when_some(row.is_open.filter(|_| is_first), |cell, is_open| {
                        let chevron = if is_open { Icon::Expanded } else { Icon::Forward };
                        cell.child(chevron.with_size(CHEVRON).text_color(colours.quiet_text))
                    })
                    .when_some(row.square.filter(|_| is_first), |cell, colour| {
                        cell.child(div().flex_none().size(SQUARE).rounded(px(2.)).bg(colour))
                    })
                    .child(div().min_w_0().truncate().child(text)),
            }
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
            .px(px(2.) - size::FOCUS_RING_WIDTH)
            .cursor_pointer()
            .when(!row.is_selected, |element| {
                element.hover(|style| style.bg(colours.hover))
            })
            .on_click(move |click, window, cx| on_click(click, window, cx))
            .child(scroll_on_focus(&handle, scroll, window, cx)),
        _ => element.px(px(2.)),
    }
}
