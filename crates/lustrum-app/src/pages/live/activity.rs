//! The chosen session: which threads are at work, and what the session does as it happens.

mod rows;
mod words;

use gpui_kit::{
    AnyElement, App, Context, Div, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Render, Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    base::TestTextExt, div, prelude::FluentBuilder, px, relative, transparent_black,
};
use jiff::tz::TimeZone;
use lustrum_format::exact_count;
use lustrum_model::{LiveEventKind, Outcome, PicturedSession, SessionKey, Timestamp};

use crate::{
    data::Data,
    navigation::Opening,
    panel_view::DIMMED,
    running::title,
    ui::{
        ActiveColours, Button, FollowScroll, HoverText, Icon, ScrollDown, ScrollUp, TextStyles, following_rows, said,
        size,
    },
};
use rows::{RowId, Rows};
use words::{AtWork, BETWEEN_CALLS, Row, Work};

const SIDE: Pixels = px(20.);
/// Of a row, past its text, where its hover and its focus ring are.
const EDGE: Pixels = px(6.);
const ROW_HEIGHT: Pixels = px(26.);
const ABOVE_TURN: Pixels = px(2.);
const TIME_WIDTH: Pixels = px(62.);
const THREAD_WIDTH: Pixels = px(124.);
const INDENT: Pixels = px(14.);
const MOST_AT_WORK: usize = 8;

pub struct Activity {
    data: Data,
    session: Option<SessionKey>,
    title: SharedString,
    rows: Rows,
    work: Work,
    /// Including those that aren't listed.
    all_at_work: u64,
    now: Timestamp,
    zone: TimeZone,
    /// What is said of the end of the session, once it has come.
    ended: Option<SharedString>,
    is_dimmed: bool,
    scroll: FollowScroll,
    /// Whether the last frame had the end in it.
    is_end_in_sight: bool,
    focus: FocusHandle,
    /// The row that the keys are at. Without one, the list as a whole has the focus and goes on following its end.
    current: Option<RowId>,
    /// Whether that row was in the last frame, and nobody has scrolled away from it.
    is_current_in_view: bool,
    has_focus: bool,
    open_focus: FocusHandle,
}

impl Activity {
    pub fn new(data: Data, cx: &mut Context<Self>) -> Self {
        Self {
            data,
            session: None,
            title: SharedString::default(),
            rows: Rows::default(),
            work: Work::default(),
            all_at_work: 0,
            now: 0,
            zone: TimeZone::UTC,
            ended: None,
            is_dimmed: false,
            scroll: FollowScroll::new(),
            is_end_in_sight: true,
            focus: cx.focus_handle().tab_stop(true),
            current: None,
            is_current_in_view: false,
            has_focus: false,
            open_focus: cx.focus_handle(),
        }
    }

    /// Shows a session as it is at this moment, or has another one take its place. Draws only if anything is different.
    pub fn show(&mut self, session: &PicturedSession, now: Timestamp, is_dimmed: bool, cx: &mut Context<Self>) {
        let summary = &session.summary;
        let title = SharedString::from(title(summary.title.as_deref()));
        let mut is_new = self.is_dimmed != is_dimmed || self.title != title;
        if self.session.as_ref() != Some(&summary.session) {
            self.begin_with(summary.session.clone());
            is_new = true;
        }
        is_new |= self.rows.events() != session.events || !self.work.is_of(summary);
        is_new |= self.all_at_work != summary.at_work.total;
        is_new |= self.ended.take().is_some();
        self.work.follow(summary, &session.events);
        self.all_at_work = summary.at_work.total;
        self.renew_rows(session);
        if is_new || (self.now != now && self.is_counting()) {
            cx.notify();
        }
        (self.now, self.title, self.is_dimmed) = (now, title, is_dimmed);
    }

    pub fn use_zone(&mut self, zone: &TimeZone, cx: &mut Context<Self>) {
        if self.zone != *zone {
            self.zone.clone_from(zone);
            cx.notify();
        }
    }

    /// Leaves everything as it was when the session ended, but for what would go on.
    pub fn end(&mut self, ended: SharedString, is_dimmed: bool, cx: &mut Context<Self>) {
        if self.ended.as_ref() != Some(&ended) || self.is_dimmed != is_dimmed {
            cx.notify();
        }
        self.ended = Some(ended);
        self.work.end(self.rows.events());
        self.all_at_work = 0;
        self.is_dimmed = is_dimmed;
    }

    pub fn is_counting(&self) -> bool {
        self.work.is_counting(self.rows.events())
    }

    fn begin_with(&mut self, session: SessionKey) {
        self.session = Some(session);
        self.rows = Rows::default();
        self.work = Work::default();
        self.current = None;
        self.scroll.reset(0);
        self.is_end_in_sight = true;
    }

    fn is_reading_a_row(&self) -> bool {
        self.has_focus && self.current.is_some()
    }

    fn renew_rows(&mut self, session: &PicturedSession) {
        let is_at_end = self.scroll.is_end_in_sight() && !self.is_reading_a_row();
        let (top, _) = self.scroll.top();
        let current = self.current.as_ref().and_then(|current| self.rows.position(current));
        let had_rows = self.rows.len();
        let Some(renewal) = self.rows.renew(&session.events, is_at_end) else {
            return;
        };
        let heir = renewal.heir_of(top);
        let place = heir.was_at.and_then(|row| self.scroll.place_of(row));
        self.scroll.replace(&renewal.gone, &renewal.added);
        if is_at_end || top >= had_rows {
            self.scroll.follow();
        } else {
            self.scroll.put(heir.at, place.unwrap_or(px(0.)));
        }
        if let (Some(current), Some(before)) = (&self.current, current)
            && self.rows.position(current).is_none()
        {
            let heir = renewal.heir_of(before).at.min(self.rows.len().saturating_sub(1));
            self.current = self.rows.ids().get(heir).cloned();
        }
    }

    /// Goes back to the end, and follows it again.
    fn follow_end(&mut self, cx: &mut Context<Self>) {
        self.current = None;
        self.rows.see_all();
        self.scroll.follow();
        cx.notify();
    }

    fn follow_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "up" => self.go_by(-1, cx),
            "down" => self.go_by(1, cx),
            "home" => self.go_to(0, cx),
            "end" => self.follow_end(cx),
            "enter" | "space" => {
                if let Some(at) = self.current.as_ref().and_then(|current| self.rows.position(current)) {
                    self.open(at, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// From the list as a whole, the first step leads to the row at the edge of what is in view.
    fn go_by(&mut self, by: isize, cx: &mut Context<Self>) {
        let current = self.current.as_ref().and_then(|current| self.rows.position(current));
        let (top, above) = self.scroll.top();
        let last = self.rows.len().saturating_sub(1);
        let to = match current {
            Some(at) => at.saturating_add_signed(by),
            None if self.scroll.is_end_in_sight() => last.saturating_add_signed(by.min(-1) + 1),
            None => {
                let first_whole = top + usize::from(above > px(0.));
                first_whole.saturating_add_signed(if by.abs() == 1 { 0 } else { by })
            }
        };
        self.go_to(to.min(last), cx);
    }

    fn go_to(&mut self, at: usize, cx: &mut Context<Self>) {
        self.current = self.rows.ids().get(at).cloned();
        if self.current.is_some() {
            self.is_current_in_view = true;
            self.scroll.reveal(at);
        }
        cx.notify();
    }

    fn go_by_page(&mut self, pages: isize, cx: &mut Context<Self>) {
        if self.has_focus {
            let rows = (self.scroll.page() / ROW_HEIGHT) as isize;
            self.go_by(pages * rows.max(1), cx);
        } else {
            self.scroll.scroll_by_page(pages as f32);
            cx.notify();
        }
    }

    fn open(&mut self, at: usize, cx: &mut Context<Self>) {
        let (Some(session), Some(event)) = (&self.session, self.rows.events().get(at)) else {
            return;
        };
        self.current = self.rows.ids().get(at).cloned();
        let (session, opening) = (session.clone(), Opening::At(words::place(event)));
        self.data.navigation.update(cx, |navigation, cx| {
            navigation.open_session_at(session, opening, cx);
        });
    }

    fn open_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_focus.focus(window, cx);
        if let Some(session) = self.session.clone() {
            self.data
                .navigation
                .update(cx, |navigation, cx| navigation.open_session(session, cx));
        }
    }

    fn heading(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let open = cx.listener(|activity, _, window, cx| activity.open_session(window, cx));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .h(px(32.))
            .mb(px(6.))
            .child(
                div()
                    .id("chosen-session")
                    .test_support()
                    .role(Role::Heading)
                    .aria_label(self.title.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .strong()
                    .child(self.title.clone()),
            )
            .child(Button::new("open-session", "Open session", open).track_focus(&self.open_focus))
    }

    fn at_work(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        if self.work.threads.is_empty() {
            return None;
        }
        let colours = cx.colours();
        let shown = self.work.threads.iter().take(MOST_AT_WORK);
        let threads: Vec<_> = shown
            .map(|thread| AtWork::new(thread, self.work.is_waiting, self.now))
            .collect();
        let others = self.all_at_work.saturating_sub(threads.len() as u64);
        let threads = threads.into_iter().enumerate().map(|(place, thread)| {
            let spoken = thread.spoken();
            let doing = div().flex().flex_1().min_w_0().gap(px(4.));
            let doing = match thread.call {
                Some((tool, descriptor)) => doing
                    .child(div().flex_none().max_w(relative(0.6)).truncate().child(tool))
                    .children(
                        descriptor.map(|text| div().min_w_0().truncate().text_color(colours.quiet_text).child(text)),
                    ),
                None => doing.child(BETWEEN_CALLS),
            };
            div()
                .id(("thread", place))
                .test_support()
                .role(Role::ListItem)
                .aria_label(spoken)
                .flex()
                .items_center()
                .h(px(24.))
                .whitespace_nowrap()
                .child(
                    div()
                        .flex_none()
                        .w(THREAD_WIDTH)
                        .pr(px(8.))
                        .truncate()
                        .child(thread.thread),
                )
                .child(doing)
                .children(thread.time.map(|time| {
                    div()
                        .id("time")
                        .test_support()
                        .role(Role::Label)
                        .aria_label(time.clone())
                        .flex_none()
                        .pl(px(8.))
                        .label()
                        .tabular_figures()
                        .child(time)
                }))
        });
        let threads: Vec<_> = threads.collect();
        let others = (others > 0).then(|| format!("and {} more", exact_count(others)));
        Some(
            above_rows(cx)
                .id("at-work")
                .test_support()
                .role(Role::List)
                .aria_label("At work now")
                .child(as_small_heading(div().child("At work now"), cx))
                .children(threads)
                .children(others.map(|others| {
                    div()
                        .id("others")
                        .test_support()
                        .role(Role::ListItem)
                        .aria_label(others.clone())
                        .label()
                        .line_height(px(24.))
                        .text_color(colours.quiet_text)
                        .child(others)
                })),
        )
    }

    fn ended(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let ended = said(self.ended.clone()?);
        Some(above_rows(cx).id("ended").child(as_small_heading(ended, cx)))
    }

    fn row(&self, at: usize, has_ring: bool, cx: &mut Context<Self>) -> AnyElement {
        let (events, ids) = (self.rows.events(), self.rows.ids());
        let (Some(event), Some(id)) = (events.get(at), ids.get(at)) else {
            return div().into_any_element();
        };
        let colours = cx.colours();
        let row = Row::new(event, events, &self.work, self.now, &self.zone);
        let (title, details) = words::details(event, &self.zone);
        let details = details.into_iter().map(|(label, value)| (label.into(), value.into()));
        let is_current = self.has_focus && self.current.as_ref() == Some(id);
        let ring = if is_current && has_ring {
            colours.accent
        } else {
            transparent_black()
        };
        let quiet = |text: String| div().text_color(colours.quiet_text).child(text);
        let outcome = row.outcome.map(|outcome| {
            let has_failed = outcome == Outcome::Failed;
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(3.))
                .pl(px(8.))
                .text_color(if has_failed {
                    colours.failure_text
                } else {
                    colours.quiet_text
                })
                .children(has_failed.then(|| Icon::Failed.with_size(px(12.)).flex_none()))
                .child(words::outcome_word(outcome))
        });
        let id = id.clone();
        let line = div()
            .id(ElementId::from(SharedString::from(format!("{id:?}"))))
            .test_support()
            .role(Role::Button)
            .aria_label(row.spoken())
            .when(is_current, |row| row.aria_active_descendant())
            .flex()
            .items_center()
            .h(ROW_HEIGHT)
            .px(EDGE - size::FOCUS_RING_WIDTH)
            .border(size::FOCUS_RING_WIDTH)
            .border_color(ring)
            .rounded(px(4.))
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(|style| style.bg(colours.hover))
            .hover_details(title.into(), details.collect())
            .on_click(cx.listener(move |activity, _, _, cx| {
                if let Some(at) = activity.rows.position(&id) {
                    activity.open(at, cx);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .w(TIME_WIDTH)
                    .label()
                    .tabular_figures()
                    .text_color(colours.quiet_text)
                    .child(row.time),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(px(4.))
                    .when(row.by.is_some(), |what| what.pl(INDENT))
                    .child(
                        // What it was done with gives way first, and without that the name does.
                        div()
                            .map(|what| match row.detail {
                                Some(_) => what.flex_none().max_w(relative(0.6)),
                                None => what.min_w_0(),
                            })
                            .truncate()
                            .when(row.is_turn, |what| what.strong())
                            .child(row.what),
                    )
                    .children(row.detail.map(|detail| quiet(detail).min_w_0().truncate()))
                    .children(row.by.map(|by| {
                        quiet(format!("in {by}"))
                            .label()
                            .line_height(px(18.))
                            .pl(px(4.))
                            .flex_none()
                            .max_w(relative(0.6))
                            .truncate()
                    })),
            )
            .children(outcome)
            .children(row.took.map(|took| {
                let text = SharedString::from(took.text);
                div()
                    .flex_none()
                    .pl(px(8.))
                    .label()
                    .tabular_figures()
                    .text_color(if took.is_running {
                        colours.text
                    } else {
                        colours.quiet_text
                    })
                    .child(text.clone())
                    .test_text(text)
            }));
        framed(line, row.is_turn, at, cx)
    }

    fn blank_row(&self, at: usize, cx: &App) -> AnyElement {
        let event = self.rows.events().get(at).map(|event| &event.event);
        let is_turn = matches!(event, Some(LiveEventKind::Turn(_)));
        framed(div().h(ROW_HEIGHT), is_turn, at, cx)
    }

    /// Looks whether the end is in sight, which is only known now.
    fn follow_layout(&mut self, cx: &mut Context<Self>) {
        let current = self.current.as_ref().and_then(|current| self.rows.position(current));
        self.is_current_in_view = current.is_some_and(|current| self.scroll.shows(current));
        let is_end_in_sight = self.scroll.is_end_in_sight();
        let is_news = is_end_in_sight && self.rows.see_all();
        if is_news || self.is_end_in_sight != is_end_in_sight {
            self.is_end_in_sight = is_end_in_sight;
            let activity = cx.entity();
            cx.defer(move |cx| activity.update(cx, |_, cx| cx.notify()));
        }
    }

    fn button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.is_end_in_sight {
            return None;
        }
        let label = match self.rows.unseen() {
            0 => "Latest".to_owned(),
            unseen => format!("{} new", exact_count(unseen as u64)),
        };
        let spoken = format!("Go to the end, {label}");
        let button = Button::new(
            "to-the-end",
            label,
            cx.listener(|activity, _, window, cx| {
                // The button goes, and the focus with it.
                activity.focus.focus(window, cx);
                activity.follow_end(cx);
            }),
        );
        Some(
            div()
                .absolute()
                .bottom(px(14.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .block_mouse_except_scroll()
                        .child(button.icon(Icon::Down).read_as(spoken).floating()),
                ),
        )
    }
}

fn framed(row: impl IntoElement, is_turn: bool, at: usize, cx: &App) -> AnyElement {
    div()
        .px(SIDE - EDGE)
        .when(is_turn, |framed| {
            let line = div().mx(EDGE).h(px(1.));
            framed
                .pt(ABOVE_TURN)
                .child(line.when(at > 0, |line| line.bg(cx.colours().hairline)))
        })
        .child(row)
        .into_any_element()
}

fn above_rows(cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .pb(px(10.))
        .mb(px(6.))
        .border_b_1()
        .border_color(cx.colours().hairline)
}

fn as_small_heading<T: Styled>(text: T, cx: &App) -> T {
    text.label().line_height(px(20.)).text_color(cx.colours().quiet_text)
}

impl Render for Activity {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.has_focus = self.focus.is_focused(window);
        if !self.has_focus {
            self.current = None;
        }
        if self.session.is_none() {
            return div().into_any_element();
        }
        let colours = cx.colours();
        let has_ring = window.last_input_was_keyboard();
        let is_whole_focused = self.has_focus && self.current.is_none() && has_ring;
        let current = self.current.as_ref().filter(|_| self.is_current_in_view);
        let (of_rows, of_blank_rows, of_layout) = (cx.entity(), cx.entity(), cx.entity());
        let rows = following_rows(
            &self.scroll,
            current.and_then(|current| self.rows.position(current)),
            move |_, cx| of_layout.update(cx, Self::follow_layout),
            move |at, _, cx| of_blank_rows.read(cx).blank_row(at, cx),
            move |at, _, cx| of_rows.update(cx, |activity, cx| activity.row(at, has_ring, cx)),
        );
        let list = div()
            .id("activity")
            .test_support()
            .role(Role::Log)
            .aria_label("Activity")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|activity, event, _, cx| activity.follow_key(event, cx)))
            .relative()
            .flex_1()
            .min_h_0()
            .child(rows)
            .children(is_whole_focused.then(|| {
                div()
                    .absolute()
                    .inset_0()
                    .border(size::FOCUS_RING_WIDTH)
                    .border_color(colours.accent)
            }))
            .children(self.button(cx));
        div()
            .id("chosen")
            .flex()
            .flex_col()
            .size_full()
            .pt(px(12.))
            .when(self.is_dimmed, |activity| activity.opacity(DIMMED))
            .on_action(cx.listener(|activity, _: &ScrollUp, _, cx| activity.go_by_page(-1, cx)))
            .on_action(cx.listener(|activity, _: &ScrollDown, _, cx| activity.go_by_page(1, cx)))
            .child(
                div()
                    .px(SIDE)
                    .child(self.heading(cx))
                    .children(self.at_work(cx))
                    .children(self.ended(cx)),
            )
            .child(list)
            .into_any_element()
    }
}
