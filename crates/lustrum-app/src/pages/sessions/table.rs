use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels, Role,
    SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, div, prelude::FluentBuilder, px,
};
use lustrum_model::{Direction, SessionColumn, SessionRow};

use super::columns::{self, Calendar, Tone};
use crate::ui::{ActiveColours, HoverText, TextStyles, size};

pub const HEAD_HEIGHT: Pixels = px(32.);
const GAP: Pixels = px(12.);
/// Between the edge of the table and what its first and last cells say, within the room that the focus ring takes.
const EDGE: Pixels = px(10.);
/// Always free before a number, so that it never touches what is beside it.
const GAP_BEFORE_NUMBER: Pixels = px(6.);

fn cell_box(column: SessionColumn, width: Pixels, place: usize, count: usize) -> gpui_kit::Div {
    let is_number = columns::is_number(column);
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(width)
        .min_w_0()
        .whitespace_nowrap()
        .when(is_number, |cell| cell.justify_end().pl(GAP_BEFORE_NUMBER))
        .when(!is_number, |cell| cell.pr(GAP))
        .when(place == 0, |cell| cell.pl(EDGE))
        .when(place + 1 == count && is_number, |cell| cell.pr(EDGE))
}

pub struct Head {
    pub column: SessionColumn,
    pub width: Pixels,
    pub sorted: Option<Direction>,
    pub is_current: bool,
}

pub fn head_cell(
    head: Head,
    place: usize,
    count: usize,
    has_ring: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let colours = cx.colours();
    let Head {
        column,
        width,
        sorted,
        is_current,
    } = head;
    let text: SharedString = match sorted {
        Some(Direction::Ascending) => format!("↑ {}", columns::head(column)).into(),
        Some(Direction::Descending) => format!("↓ {}", columns::head(column)).into(),
        None => columns::head(column).into(),
    };
    let name = match sorted {
        Some(direction) => format!(
            "{}, sorted, {}",
            columns::spoken_head(column),
            columns::spoken_order(column, direction)
        ),
        None => columns::spoken_head(column).to_owned(),
    };
    // Past the text only, on the side where the neighbour leaves room.
    let (past_left, past_right) = if columns::is_number(column) {
        (px(2.), px(-4.))
    } else {
        (px(-4.), px(4.))
    };
    cell_box(column, width, place, count)
        .id(("head", column as usize))
        .test_support()
        .role(Role::ColumnHeader)
        .aria_column_index(column as usize)
        .aria_label(name)
        .when(is_current, |cell| cell.aria_active_descendant())
        .h_full()
        .cursor_pointer()
        .label()
        .text_color(colours.quiet_text)
        .relative()
        .when(is_current && has_ring, |cell| {
            cell.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(past_left)
                    .right(past_right)
                    .border(size::FOCUS_RING_WIDTH)
                    .border_color(colours.accent),
            )
        })
        .when(sorted.is_some(), |cell| cell.strong().text_color(colours.text))
        .hover(|style| style.bg(colours.hover))
        .on_click(on_click)
        .child(div().min_w_0().truncate().child(text))
        .into_any_element()
}

pub struct RowState {
    pub at: usize,
    pub is_selected: bool,
    pub is_current: bool,
    pub has_ring: bool,
    pub is_last: bool,
}

fn row_box(id: impl Into<ElementId>, state: &RowState, cx: &App) -> gpui_kit::Stateful<gpui_kit::Div> {
    let colours = cx.colours();
    let ring = if state.is_current && state.has_ring {
        colours.accent
    } else {
        gpui_kit::transparent_black()
    };
    div()
        .id(id)
        .relative()
        .flex()
        .w_full()
        .h(size::SESSION_ROW_HEIGHT)
        .when(!state.is_last, |row| {
            row.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(1.))
                    .bg(colours.hairline),
            )
        })
        .border(size::FOCUS_RING_WIDTH)
        .border_color(ring)
}

pub fn placeholder(state: &RowState, widths: &[(SessionColumn, Pixels)], cx: &App) -> AnyElement {
    let colours = cx.colours();
    let cells = widths.iter().enumerate().map(|(place, &(column, width))| {
        let bar = div()
            .h(px(8.))
            .w((width - GAP * 2.)
                .max(px(0.))
                .min(if columns::is_number(column) { px(36.) } else { px(120.) }))
            .rounded(px(4.))
            .bg(colours.track);
        cell_box(column, width, place, widths.len()).child(bar)
    });
    row_box(("row", state.at), state, cx)
        .test_support()
        .role(Role::Row)
        .aria_label("Loading")
        .aria_row_index(state.at + 1)
        .when(state.is_current, |row| row.aria_active_descendant())
        .children(cells)
        .into_any_element()
}

pub fn row(
    state: &RowState,
    row: &SessionRow,
    widths: &[(SessionColumn, Pixels)],
    calendar: &Calendar,
    focus: &FocusHandle,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let colours = cx.colours();
    let cells = widths.iter().enumerate().map(|(place, &(column, width))| {
        let value = columns::value(column, row, calendar);
        let colour = match value.tone {
            Tone::Plain => colours.text,
            Tone::Quiet => colours.quiet_text,
            Tone::Failed => colours.failure_text,
        };
        let text = div()
            .min_w_0()
            .truncate()
            .when(column == SessionColumn::Branches && value.tone == Tone::Plain, |text| {
                text.distinct_letters()
            })
            .child(value.text.clone());
        cell_box(column, width, place, widths.len())
            .id(("cell", column as usize))
            .test_support()
            .role(Role::Cell)
            .aria_column_index(column as usize)
            .aria_label(value.text)
            .text_color(colour)
            .when(columns::is_number(column), |cell| cell.tabular_figures())
            .when(column == SessionColumn::Cost, |cell| cell.strong())
            .child(text)
            .when_some(value.whole, |cell, whole| cell.hover_text(whole))
    });
    let focus = focus.clone();
    // By its session, so that a press and a release on either side of an update don't make a click on another one.
    let id = SharedString::from(format!("{} {}", row.session.agent_type, row.session.id));
    row_box(id, state, cx)
        .test_support()
        .role(Role::Row)
        .aria_label(columns::spoken(row, calendar))
        .aria_row_index(state.at + 1)
        .aria_selected(state.is_selected)
        .when(state.is_current, |row| row.aria_active_descendant())
        .cursor_pointer()
        .when(state.is_selected, |row| row.bg(colours.accent_tint))
        .when(!state.is_selected, |row| row.hover(|style| style.bg(colours.hover)))
        .on_click(move |click, window, cx| {
            focus.focus(window, cx);
            on_click(click, window, cx);
        })
        .children(cells)
        .into_any_element()
}
