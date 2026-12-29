mod columns;
mod paging;
mod table;
#[cfg(test)]
mod tests;

use std::{ops::Range, rc::Rc};

use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    Pixels, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, TestSupportExt, Window,
    container_query, div, prelude::FluentBuilder, px,
};
use jiff::{civil::Date, tz::TimeZone};
use lustrum_format::counted;
use lustrum_model::{Direction, Filter, SessionColumn, SessionKey, SessionPage, SessionsRequest};

use crate::{
    data::{Chosen, Content, Data, Dates, FilterChanged, Panel, Place, Trouble},
    navigation::Page,
    panel_view::{DIMMED, panel_view, trouble_line},
    ui::{ActiveColours, Button, Icon, Message, RowScroll, TextStyles, size, virtual_rows},
};
use columns::Calendar;
use paging::{LIMIT, next_offset, row_at};

const SIDE: Pixels = px(12.);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Order {
    by: SessionColumn,
    direction: Direction,
}

impl Order {
    fn of(request: &SessionsRequest) -> Self {
        Self {
            by: request.sort_by,
            direction: request.direction,
        }
    }
}

#[derive(Debug, Clone)]
struct Selected {
    at: usize,
    /// `None` until the row has arrived.
    session: Option<SessionKey>,
}

struct Seen {
    /// What had been chosen when it was asked for.
    chosen: Chosen,
    question: Rc<SessionsRequest>,
    value: Rc<SessionPage>,
}

pub struct SessionsPage {
    data: Data,
    panel: Entity<Panel<SessionsRequest>>,
    order: Order,
    /// Where the rows to be asked for begin, under `filter`. Under any other filter, at the first.
    offset: usize,
    filter: Option<Filter>,
    chosen: Chosen,
    is_heading_up: bool,
    /// The first row in view, when the view was last followed.
    first_in_view: usize,
    selected: Option<Selected>,
    seen: Option<Seen>,
    scroll: RowScroll,
    rows_focus: FocusHandle,
    heads_focus: FocusHandle,
    head: SessionColumn,
    _subscriptions: [Subscription; 2],
}

fn question(order: Order, offset: usize, under: Option<Filter>) -> impl Fn(&Filter) -> SessionsRequest {
    move |filter| SessionsRequest {
        filter: filter.clone(),
        sort_by: order.by,
        direction: order.direction,
        offset: if under.as_ref() == Some(filter) {
            u32::try_from(offset).unwrap_or(u32::MAX)
        } else {
            0
        },
        limit: LIMIT as u32,
    }
}

impl SessionsPage {
    pub fn new(data: Data, cx: &mut Context<Self>) -> Self {
        let order = Order {
            by: SessionColumn::Cost,
            direction: Direction::Descending,
        };
        let panel = data.panel(Place::Page(Page::Sessions), question(order, 0, None), cx);
        let subscriptions = [
            cx.observe(&panel, |page, _, cx| {
                page.follow_answer(cx);
                cx.notify();
            }),
            cx.subscribe(&data.filter, |page, filter, _: &FilterChanged, cx| {
                let chosen = filter.read(cx).chosen();
                // A new day changes what the same choice means, and leaves the list where it is.
                if page.chosen != *chosen {
                    page.chosen = chosen.clone();
                    page.offset = 0;
                }
                page.ask(cx);
            }),
        ];
        Self {
            data,
            panel,
            order,
            offset: 0,
            filter: None,
            chosen: Chosen::default(),
            is_heading_up: false,
            first_in_view: 0,
            selected: None,
            seen: None,
            scroll: RowScroll::new(size::SESSION_ROW_HEIGHT),
            rows_focus: cx.focus_handle().tab_stop(true),
            heads_focus: cx.focus_handle().tab_stop(true),
            head: order.by,
            _subscriptions: subscriptions,
        }
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        self.filter = self.data.filter.read(cx).filter().cloned();
        let question = question(self.order, self.offset, self.filter.clone());
        self.panel.update(cx, |panel, cx| panel.change_question(question, cx));
    }

    fn sort_by(&mut self, column: SessionColumn, cx: &mut Context<Self>) {
        let direction = if self.order.by == column {
            match self.order.direction {
                Direction::Ascending => Direction::Descending,
                Direction::Descending => Direction::Ascending,
            }
        } else {
            columns::first_direction(column)
        };
        self.order = Order { by: column, direction };
        self.head = column;
        self.offset = 0;
        self.ask(cx);
        cx.notify();
    }

    fn is_current(&self, question: &SessionsRequest, cx: &App) -> bool {
        Order::of(question) == self.order && self.data.filter.read(cx).filter() == Some(&question.filter)
    }

    fn follow_answer(&mut self, cx: &mut Context<Self>) {
        let Content::Value { question, value, .. } = self.panel.read(cx).content(cx) else {
            return;
        };
        let (question, value) = (question.clone(), value.clone());
        let chosen = self.data.filter.read(cx).chosen().clone();
        if let Some(seen) = &self.seen {
            if Rc::ptr_eq(&seen.value, &value) {
                return;
            }
            let is_same_list = seen.chosen == chosen && Order::of(&seen.question) == Order::of(&question);
            if is_same_list {
                let in_view = self.scroll.in_view(seen.value.total as usize);
                let by = paging::shift(
                    (&seen.value, seen.question.offset as usize),
                    (&value, question.offset as usize),
                    in_view,
                );
                // At the very top, newer sessions come into view instead, unless something is selected.
                if self.scroll.top() > px(0.) || self.selected.is_some() {
                    self.scroll
                        .scroll_to(self.scroll.top() + self.scroll.row_height() * by as f32);
                }
                if let Some(selected) = &mut self.selected {
                    selected.at = selected.at.saturating_add_signed(by);
                }
            } else {
                self.scroll.scroll_to(px(0.));
                self.selected = None;
            }
        }
        if let Some(selected) = &mut self.selected {
            let offset = question.offset as usize;
            let found = selected
                .session
                .as_ref()
                .and_then(|session| value.rows.iter().position(|row| &row.session == session));
            match found {
                Some(place) => selected.at = offset + place,
                None => {
                    selected.at = selected.at.min((value.total as usize).saturating_sub(1));
                    if selected.session.is_none() {
                        selected.session = row_at(&value, offset, selected.at).map(|row| row.session.clone());
                    }
                }
            }
        }
        self.seen = Some(Seen {
            chosen,
            question,
            value,
        });
    }

    fn follow_view(
        &mut self,
        question: &SessionsRequest,
        value: &SessionPage,
        has_failed: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.is_current(question, cx) {
            return;
        }
        if self.filter.as_ref() != Some(&question.filter) {
            self.filter = Some(question.filter.clone());
            self.offset = 0;
        }
        let total = value.total as usize;
        let in_view = self.scroll.in_view(total);
        if in_view.start != self.first_in_view {
            self.is_heading_up = in_view.start < self.first_in_view;
            self.first_in_view = in_view.start;
        }
        let shown = question.offset as usize..question.offset as usize + value.rows.len();
        let is_within = |rows: &Range<usize>| rows.start <= in_view.start && in_view.end <= rows.end;
        // The answer under way would take away rows that are on screen.
        let would_blank = is_within(&shown) && !is_within(&(self.offset..self.offset + LIMIT));
        let is_answered = has_failed || question.offset as usize == self.offset || would_blank;
        if let Some(offset) = next_offset(self.offset, is_answered, in_view, total, self.is_heading_up) {
            self.offset = offset;
            self.ask(cx);
        }
    }

    fn current(&self, total: usize) -> usize {
        let at = self
            .selected
            .as_ref()
            .map_or_else(|| self.scroll.first_whole_row(), |selected| selected.at);
        at.min(total.saturating_sub(1))
    }

    fn session_at(&self, at: usize) -> Option<SessionKey> {
        let seen = self.seen.as_ref()?;
        row_at(&seen.value, seen.question.offset as usize, at).map(|row| row.session.clone())
    }

    fn select(&mut self, at: usize) {
        let session = self.session_at(at);
        self.selected = Some(Selected { at, session });
    }

    fn open(&mut self, session: SessionKey, cx: &mut Context<Self>) {
        self.data
            .navigation
            .update(cx, |navigation, cx| navigation.open_session(session, cx));
    }

    fn follow_row_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(total) = self.seen.as_ref().map(|seen| seen.value.total as usize) else {
            return;
        };
        if total == 0 || event.keystroke.modifiers.modified() {
            return;
        }
        let current = self.current(total);
        let whole_rows = self.scroll.height() / self.scroll.row_height();
        let page = (whole_rows.floor() as usize).saturating_sub(1).max(1);
        let to = match event.keystroke.key.as_str() {
            "up" => current.saturating_sub(1),
            "down" => current + 1,
            "pageup" => current.saturating_sub(page),
            "pagedown" => current + page,
            "home" => 0,
            "end" => total - 1,
            "enter" => {
                cx.stop_propagation();
                // The row with the ring, or the selected session while its row is still to come.
                if self.session_at(current).is_some() {
                    self.select(current);
                }
                let session = self.selected.as_ref().and_then(|selected| selected.session.clone());
                if let Some(session) = session {
                    self.open(session, cx);
                }
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        let to = to.min(total - 1);
        self.select(to);
        self.scroll.reveal(to);
        cx.notify();
    }

    fn follow_head_key(&mut self, event: &KeyDownEvent, shown: &[SessionColumn], cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let at = shown.iter().position(|column| *column == self.head).unwrap_or(0);
        let last = shown.len().saturating_sub(1);
        let to = match event.keystroke.key.as_str() {
            "left" => at.saturating_sub(1),
            "right" => (at + 1).min(last),
            "home" => 0,
            "end" => last,
            "enter" | "space" => {
                cx.stop_propagation();
                if let Some(&column) = shown.get(at) {
                    self.sort_by(column, cx);
                }
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        if let Some(&column) = shown.get(to) {
            self.head = column;
            cx.notify();
        }
    }

    fn empty(&self, question: &SessionsRequest, value: &SessionPage) -> Message {
        let filter = &question.filter;
        let is_narrowed = *filter != Filter::new(filter.time_zone.clone(), filter.dates);
        let change = |id: &'static str, label: &'static str, change: fn(&mut Chosen)| {
            let filter = self.data.filter.clone();
            Button::new(id, label, move |_, _, cx| {
                filter.update(cx, |filter, cx| filter.change(change, cx));
            })
        };
        if value.period.is_some() && is_narrowed {
            return Message::new(
                Icon::Sessions,
                "No session passes the filters",
                "None sent a message that all of them let through.",
            )
            .child(change("clear-filters", "Clear filters", |chosen| {
                *chosen = Chosen {
                    dates: chosen.dates,
                    ..Chosen::default()
                };
            }));
        }
        if filter.dates.first.is_some() {
            return Message::new(
                Icon::Sessions,
                "No session in these dates",
                "No session sent a message in them.",
            )
            .child(change("all-time", "Show all time", |chosen| {
                chosen.dates = Dates::AllTime
            }));
        }
        Message::new(
            Icon::Sessions,
            "No session has been recorded",
            "The status at the foot of the navigation says what Lustrum reads.",
        )
    }

    fn table(
        &mut self,
        question: &Rc<SessionsRequest>,
        value: &Rc<SessionPage>,
        has_failed: bool,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if value.total == 0 {
            return self.empty(question, value).into_any_element();
        }
        let total = value.total as usize;
        self.follow_view(question, value, has_failed, cx);
        let colours = cx.colours();
        let width = width - size::FOCUS_RING_WIDTH * 2.;
        let widths = columns::layout(width, question.sort_by);
        let shown: Vec<_> = widths.iter().map(|&(column, _)| column).collect();
        if !shown.contains(&self.head) {
            self.head = question.sort_by;
        }
        let has_keyboard = window.last_input_was_keyboard();
        let heads_have_focus = self.heads_focus.is_focused(window);
        let rows_have_focus = self.rows_focus.is_focused(window);

        let heads = widths.iter().enumerate().map(|(place, &(column, width))| {
            let head = table::Head {
                column,
                width,
                sorted: (column == question.sort_by).then_some(question.direction),
                is_current: heads_have_focus && column == self.head,
            };
            let on_click = cx.listener(move |page, _, _, cx| page.sort_by(column, cx));
            table::head_cell(head, place, widths.len(), has_keyboard, on_click, cx)
        });
        let heads: Vec<_> = heads.collect();
        let heads = div()
            .id("heads")
            .test_support()
            .role(Role::Row)
            .aria_label("Column heads")
            .aria_row_index(0)
            .track_focus(&self.heads_focus)
            .on_key_down(cx.listener(move |page, event, _, cx| page.follow_head_key(event, &shown, cx)))
            .flex()
            .flex_none()
            .h(table::HEAD_HEIGHT)
            .px(size::FOCUS_RING_WIDTH)
            .border_b_1()
            .border_color(colours.strong_line)
            .children(heads);

        let time_zone = self.data.filter.read(cx).time_zone().cloned();
        let calendar = Calendar {
            zone: time_zone.unwrap_or(TimeZone::UTC),
            today: self.data.filter.read(cx).today().unwrap_or(Date::ZERO),
        };
        let current = rows_have_focus.then(|| self.current(total));
        let selected = self.selected.as_ref().and_then(|selected| selected.session.clone());
        let (question, value, page) = (question.clone(), value.clone(), cx.entity());
        let focus = self.rows_focus.clone();
        let rows = virtual_rows("session-rows", total, &self.scroll, move |at, _, cx| {
            let row = row_at(&value, question.offset as usize, at);
            let state = table::RowState {
                at,
                is_selected: row.is_some_and(|row| selected.as_ref() == Some(&row.session)),
                is_current: current == Some(at),
                has_ring: has_keyboard,
                is_last: at + 1 == total,
            };
            let Some(row) = row else {
                return table::placeholder(&state, &widths, cx);
            };
            let (page, session) = (page.clone(), row.session.clone());
            let open = move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                page.update(cx, |page, cx| {
                    page.selected = Some(Selected {
                        at,
                        session: Some(session.clone()),
                    });
                    page.open(session.clone(), cx);
                    cx.notify();
                });
            };
            table::row(&state, row, &widths, &calendar, &focus, open, cx)
        });
        let name: SharedString = counted(total as u64, "session").into();
        div()
            .id("sessions")
            .role(Role::Table)
            .aria_label("Sessions")
            .aria_row_count(total + 1)
            .aria_column_count(SessionColumn::ALL.len())
            .flex()
            .flex_col()
            .size_full()
            .child(heads)
            .child(
                div()
                    .id("session-body")
                    .test_support()
                    .role(Role::RowGroup)
                    .aria_label(name)
                    .track_focus(&self.rows_focus)
                    .on_key_down(cx.listener(|page, event, _, cx| page.follow_row_key(event, cx)))
                    .flex_1()
                    .min_h_0()
                    .child(rows),
            )
            .into_any_element()
    }

    fn count_line(&self, total: u64, cx: &App) -> impl IntoElement + use<> {
        let count: SharedString = counted(total, "session").into();
        div()
            .id("session-count")
            .test_support()
            .role(Role::Heading)
            .aria_label(count.clone())
            .flex()
            .flex_none()
            .items_baseline()
            .gap(px(16.))
            .px(SIDE)
            .child(div().flex_none().strong().child(count))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .label()
                    .text_color(cx.colours().quiet_text)
                    .child("Each row counts only what passes the filters. Costs are API-equivalent."),
            )
    }
}

impl Render for SessionsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = match self.panel.read(cx).content(cx) {
            Content::Value {
                question,
                value,
                is_dimmed,
                trouble,
                ..
            } => Some((question.clone(), value.clone(), is_dimmed, trouble.cloned())),
            Content::Nothing { .. } | Content::Failed(_) => None,
        };
        let Some((question, value, is_slow, trouble)) = shown else {
            let data = self.data.clone();
            return panel_view(&self.panel, &data, window, cx, |_, _, _, _| div()).into_any_element();
        };
        // Rows of the same list that are still to come have placeholders, so only an older list is dimmed.
        let is_dimmed = is_slow && !self.is_current(&question, cx);
        let count = (value.total > 0).then(|| self.count_line(value.total, cx));
        let has_failed = trouble.is_some();
        let trouble = trouble.map(|trouble: Trouble| trouble_line(&trouble, &self.panel, cx).into_any_element());
        let page = cx.entity();
        // Only the layout knows the width that the table gets: on some systems the window also has what surrounds the app.
        let table = container_query(move |room, window, cx| {
            page.update(cx, |page, cx| {
                page.table(&question, &value, has_failed, room.width, window, cx)
            })
        });
        div()
            .id(("panel", self.panel.entity_id()))
            .flex()
            .flex_col()
            .size_full()
            .pt(px(12.))
            .px(SIDE)
            .gap(px(8.))
            .children(trouble.map(|trouble| div().px(SIDE).child(trouble)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(8.))
                    .when(is_dimmed, |part| part.opacity(DIMMED))
                    .children(count)
                    .child(div().flex_1().min_h_0().child(table)),
            )
            .into_any_element()
    }
}
