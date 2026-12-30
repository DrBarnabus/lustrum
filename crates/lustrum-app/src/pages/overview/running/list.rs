use gpui_kit::{
    App, Axis, Context, ElementId, Entity, InteractiveElement, IntoElement, MouseDownEvent, ParentElement, Pixels,
    Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, deferred, div,
    prelude::FluentBuilder, px, relative,
};
use lustrum_format::{count, exact_count, money, one_line};

use super::{HEIGHT, LEFT, RIGHT, RunningLine};
use crate::{
    running::{self, Running, State, id_of, sign},
    ui::{ActiveColours, HoverText, Roving, ScrollDown, ScrollUp, TextStyles, floating, scroll_on_focus, size},
    wording::{NOT_KNOWN, cost, exact_cost},
};

/// The one with less has no column for calls.
const WIDTH: Pixels = px(1000.);
const NARROW_WIDTH: Pixels = px(700.);
const HEAD_HEIGHT: Pixels = px(26.);
const ROW_HEIGHT: Pixels = px(28.);
const GAP_BELOW: Pixels = px(6.);
/// The title bar, the filter bar, the line itself and what stays free around the list.
const AROUND_LIST: Pixels = px(150.);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    State,
    Session,
    Project,
    Call,
    Subagents,
    Context,
    Cost,
}

impl Column {
    fn head(self) -> &'static str {
        match self {
            Self::State => "State",
            Self::Session => "Session",
            Self::Project => "Project",
            Self::Call => "Current call",
            Self::Subagents => "Subagents",
            Self::Context => "Context",
            Self::Cost => "Cost so far",
        }
    }

    fn is_number(self) -> bool {
        matches!(self, Self::Subagents | Self::Context | Self::Cost)
    }
}

fn columns(is_wide: bool) -> &'static [(Column, f32)] {
    if is_wide {
        &[
            (Column::State, 0.17),
            (Column::Session, 0.245),
            (Column::Project, 0.115),
            (Column::Call, 0.17),
            (Column::Subagents, 0.11),
            (Column::Context, 0.1),
            (Column::Cost, 0.09),
        ]
    } else {
        &[
            (Column::State, 0.22),
            (Column::Session, 0.31),
            (Column::Project, 0.14),
            (Column::Subagents, 0.11),
            (Column::Context, 0.1),
            (Column::Cost, 0.12),
        ]
    }
}

fn text(column: Column, session: &Running) -> Option<String> {
    match column {
        Column::State => Some(running::state(session.state).to_owned()),
        Column::Session => Some(running::title(session.title.as_deref())),
        Column::Project => session
            .project
            .as_ref()
            .map(|project| one_line(&project.display_name).into_owned()),
        Column::Call => session.call.as_ref().map(running::call),
        Column::Subagents => Some(exact_count(session.subagents)),
        Column::Context => session.context_tokens.map(count),
        Column::Cost => session.cost.map(|spent| cost(spent, money)),
    }
}

/// What a cell without a text says, unless it stays empty.
fn missing(column: Column, state: State) -> &'static str {
    match column {
        Column::Call if state == State::Busy => "None",
        Column::Call => "",
        Column::Project => NOT_KNOWN,
        _ => "-",
    }
}

/// With every digit, and with the call even if it has no column.
fn details(session: &Running) -> Vec<(SharedString, SharedString)> {
    let project = session.project.as_ref().map(|project| match &project.host {
        Some(host) => format!("{} on {host}", project.root_path),
        None => project.root_path.clone(),
    });
    let context = session.context_tokens;
    let context = context.map(|tokens| format!("{} tokens", exact_count(tokens)));
    let details = [
        ("State", Some(running::state(session.state).to_owned())),
        ("Project", project.map(|project| one_line(&project).into_owned())),
        ("Current call", session.call.as_ref().map(|call| call.name.clone())),
        ("Subagents", Some(exact_count(session.subagents))),
        ("Context", context),
        ("Cost so far", session.cost.map(exact_cost)),
    ];
    let known = details.into_iter().filter_map(|(label, value)| Some((label, value?)));
    known.map(|(label, value)| (label.into(), value.into())).collect()
}

/// Without what changes all the time, because a screen reader reads the name of the current row out again.
fn spoken(session: &Running) -> String {
    let details = details(session).into_iter();
    let lasting = details.filter(|(label, _)| ["State", "Project", "Subagents"].contains(&label.as_ref()));
    let lasting = lasting.map(|(label, value)| format!(". {label}: {value}"));
    [running::title(session.title.as_deref())]
        .into_iter()
        .chain(lasting)
        .collect()
}

impl RunningLine {
    pub(super) fn list(
        &mut self,
        room: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_wide = room >= WIDTH + LEFT + RIGHT;
        let columns = columns(is_wide);
        let sessions = self.sessions.clone().unwrap_or_default();
        let ids: Vec<_> = sessions.iter().map(|session| id_of(&session.session)).collect();
        let roving = Roving::of("running-rows".into(), &ids, window, cx);
        if std::mem::take(&mut self.is_focus_wanted)
            && let Some(first) = roving.read(cx).current()
        {
            first.focus(window, cx);
            window.on_next_frame(|window, _| window.refresh());
        }
        let rows: Vec<_> = sessions
            .iter()
            .zip(&ids)
            .filter_map(|(session, id)| {
                let focus = roving.read(cx).stop(id)?;
                let key = session.session.clone();
                let colours = cx.colours();
                let is_current = focus.is_focused(window);
                let row = div()
                    .id(id.clone())
                    .test_support()
                    .role(Role::Row)
                    .aria_label(spoken(session))
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(ROW_HEIGHT)
                    .px(px(8.))
                    .cursor_pointer()
                    .track_focus(&focus)
                    .when(is_current, |row| row.bg(colours.accent_tint))
                    .when(!is_current, |row| row.hover(|style| style.bg(colours.hover)))
                    .hover_details(running::title(session.title.as_deref()).into(), details(session))
                    .on_click(cx.listener(move |line, _, window, cx| line.open_session(key.clone(), window, cx)))
                    .children(columns.iter().map(|(column, share)| cell(*column, *share, session, cx)))
                    .child(scroll_on_focus(&focus, &self.scroll, window, cx));
                Some(row)
            })
            .collect();
        let head = div()
            .id("head")
            .role(Role::Row)
            .flex()
            .flex_none()
            .items_center()
            .h(HEAD_HEIGHT)
            .px(px(8.))
            .children(columns.iter().map(|(column, share)| {
                sized(*column, *share)
                    .id(column.head())
                    .role(Role::ColumnHeader)
                    .aria_label(column.head())
                    .label()
                    .text_color(cx.colours().quiet_text)
                    .children((*column != Column::State).then(|| column.head()))
            }));
        let bounds = self.bounds.clone();
        let close = cx.listener(|line: &mut Self, _: &MouseDownEvent, _, cx| line.close_list(cx));
        let surface = floating(cx)
            .id("running-list")
            .test_support()
            .role(Role::Table)
            .aria_label("All running sessions")
            .absolute()
            .bottom(HEIGHT + GAP_BELOW)
            .right(RIGHT)
            .flex()
            .flex_col()
            .w(if is_wide { WIDTH } else { NARROW_WIDTH })
            .max_h(window.viewport_size().height - AROUND_LIST)
            .px(px(10.))
            .pt(px(6.))
            .pb(px(10.))
            .on_mouse_down_out(move |event, window, cx| {
                // The button in the line closes it by itself.
                if !bounds.get().contains(&event.position) {
                    close(event, window, cx);
                }
            })
            .on_action(go_by_page::<ScrollUp>(-1, &self.scroll, &roving, &ids))
            .on_action(go_by_page::<ScrollDown>(1, &self.scroll, &roving, &ids))
            .on_key_down(move |event, window, cx| {
                Roving::follow_key(&roving, &ids, Axis::Vertical, event, window, cx);
                // The line that contains the list would move its own focus.
                let is_for_line = matches!(event.keystroke.key.as_str(), "left" | "right");
                if is_for_line && !event.keystroke.modifiers.modified() {
                    cx.stop_propagation();
                }
            })
            .child(head)
            .child(
                div()
                    .id("running-rows")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows),
            );
        deferred(surface).with_priority(1)
    }
}

fn go_by_page<A>(
    pages: isize,
    scroll: &ScrollHandle,
    roving: &Entity<Roving>,
    rows: &[ElementId],
) -> impl Fn(&A, &mut Window, &mut App) + use<A> {
    let (scroll, roving, rows) = (scroll.clone(), roving.clone(), rows.to_vec());
    move |_, window, cx| {
        // The last one of a page is the first of the next.
        let page = (scroll.bounds().size.height / ROW_HEIGHT) as isize - 1;
        Roving::go_by(&roving, &rows, pages * page.max(1), window, cx);
    }
}

fn sized(column: Column, share: f32) -> gpui_kit::Div {
    div()
        .flex_none()
        .w(relative(share))
        .min_w_0()
        .truncate()
        .when(column.is_number(), |cell| cell.text_right())
        .when(!column.is_number(), |cell| cell.pr(size::FOCUS_RING_WIDTH * 4.))
}

fn cell(column: Column, share: f32, session: &Running, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let known = text(column, session);
    let is_quiet = known.is_none() || column == Column::Call || column == Column::Subagents && session.subagents == 0;
    let text = known.unwrap_or_else(|| missing(column, session.state).to_owned());
    let spoken = match (column, &session.call) {
        (Column::Call, Some(call)) => call.name.clone(),
        _ => text.clone(),
    };
    let cell = sized(column, share)
        .id(column.head())
        .test_support()
        .role(Role::Cell)
        .aria_label(spoken)
        .when(is_quiet, |cell| cell.text_color(colours.quiet_text))
        .when(column.is_number(), TextStyles::tabular_figures);
    if column != Column::State {
        return cell.child(text);
    }
    let is_waiting = session.state == State::Waiting;
    cell.flex()
        .items_center()
        .gap(px(8.))
        .when(is_waiting, |cell| cell.strong().text_color(colours.attention_text))
        .child(sign(session.state, cx))
        .child(text)
}
