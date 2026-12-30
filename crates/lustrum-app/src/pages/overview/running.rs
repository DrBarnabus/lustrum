//! The line at the foot of the page with the sessions that are running, and the list of all of them above it.

mod list;
#[cfg(test)]
mod tests;
mod words;

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    App, AppContext, Axis, Bounds, Context, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Pixels, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, TestSupportExt, Window, actions, canvas, container_query, div, prelude::FluentBuilder, px,
};
use lustrum_model::SessionKey;

use crate::{
    data::{Data, Place},
    navigation::Page,
    panel_view::DIMMED,
    running::{self, Board, Running, State},
    ui::{ActiveColours, Button, FocusRingInside, HoverText, Icon, Roving, TextStyles, size, width_of_body},
};
use words::{Line, MOST_NAMES, Many, Widths};

actions!(lustrum, [CloseRunningList]);

const PLACE: Place = Place::Page(Page::Overview);
const LIST_CONTEXT: &str = "RunningList";
const HEIGHT: Pixels = px(40.);
const LEFT: Pixels = size::PAGE_PADDING;
const RIGHT: Pixels = px(14.);
const GAP: Pixels = px(8.);
const GAP_AFTER_COUNT: Pixels = px(20.);
const GAP_BEFORE_OTHERS: Pixels = px(32.);
const ICON: Pixels = px(16.);
const EDGE: Pixels = px(4.);
/// What the measured text and the drawn one can differ by.
const SLACK: f32 = 4.;
const SHOW_ALL: &str = "Show all";
const HIDE: &str = "Hide";
/// What of a button isn't its text.
const AROUND_BUTTON: f32 = 34.;

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseRunningList, Some(LIST_CONTEXT))]);
}

pub struct RunningLine {
    data: Data,
    board: Board,
    /// `None` until it is known who is running.
    sessions: Option<Vec<Running>>,
    is_dimmed: bool,
    is_open: bool,
    /// Whether the list has just been opened and still has to get the focus.
    is_focus_wanted: bool,
    focus: FocusHandle,
    /// The names and the button. The focus comes back to them from a session.
    stops: Entity<Roving>,
    scroll: ScrollHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _next_look: Task<()>,
    _subscriptions: [Subscription; 2],
}

impl RunningLine {
    pub fn new(data: Data, cx: &mut Context<Self>) -> Self {
        let line = cx.entity();
        data.running
            .update(cx, |running, cx| running.follow_for(&line, PLACE, cx));
        let subscriptions = [
            cx.observe(&data.running, |line, _, cx| line.look(cx)),
            cx.observe(&data.shown, |line, _, cx| line.look(cx)),
        ];
        Self {
            data,
            board: Board::default(),
            sessions: None,
            is_dimmed: false,
            is_open: false,
            is_focus_wanted: false,
            focus: cx.focus_handle(),
            stops: cx.new(|_| Roving::default()),
            scroll: ScrollHandle::new(),
            bounds: Rc::default(),
            _next_look: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    /// Draws the line again only if something in it is different.
    fn look(&mut self, cx: &mut Context<Self>) {
        self._next_look = Task::ready(());
        if !self.data.shown.read(cx).shows(PLACE, cx) {
            self.is_open = false;
            return;
        }
        let running = self.data.running.read(cx);
        let (is_followed, is_dimmed) = (running.is_followed(), running.is_dimmed());
        let sessions = match running.picture() {
            Some(picture) => {
                let has_calls = self.is_open || picture.sessions.len() == 1;
                let (sessions, next) = self.board.look(picture, running.now(), has_calls);
                if let Some(next) = next.filter(|_| is_followed) {
                    let timer = cx.background_executor().timer(next);
                    self._next_look = cx.spawn(async move |line, cx| {
                        timer.await;
                        let _ = line.update(cx, Self::look);
                    });
                }
                Some(sessions)
            }
            None => {
                self.board = Board::default();
                None
            }
        };
        if self.is_dimmed != is_dimmed {
            self.is_dimmed = is_dimmed;
            cx.notify();
        }
        if self.sessions != sessions {
            self.is_open &= sessions.as_ref().is_some_and(|sessions| !sessions.is_empty());
            self.sessions = sessions;
            cx.notify();
        }
    }

    fn open_list(&mut self, cx: &mut Context<Self>) {
        self.is_open = true;
        self.is_focus_wanted = true;
        self.look(cx);
        cx.notify();
    }

    fn close_list(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        self.look(cx);
        cx.notify();
    }

    fn leave_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(button) = self.stops.read(cx).stop(&SHOW_ALL.into()) {
            button.focus(window, cx);
        }
        self.close_list(cx);
    }

    fn toggle_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open {
            self.leave_list(window, cx);
        } else {
            self.open_list(cx);
        }
    }

    /// The focus has to be somewhere that it can come back to from the session.
    fn open_session(&mut self, session: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let from = if self.is_open { SHOW_ALL.into() } else { id_of(&session) };
        if let Some(stop) = self.stops.read(cx).stop(&from) {
            stop.focus(window, cx);
        }
        self.is_open = false;
        self.data
            .navigation
            .update(cx, |navigation, cx| navigation.open_session(session, cx));
    }

    fn content(&mut self, room: Pixels, window: &mut Window, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let Some(sessions) = &self.sessions else {
            return div().into_any_element();
        };
        let colours = cx.colours();
        let line = Line::new(sessions);
        let spoken = format!("Running now: {}", line.spoken());
        let has_button = self.is_open || matches!(line, Line::Many(_));
        let named: Vec<_> = match &line {
            Line::Nothing => Vec::new(),
            Line::One { session, title, .. } => vec![(session.clone(), title.clone())],
            Line::Many(many) => {
                let waiting = many.waiting.iter().flat_map(|waiting| &waiting.sessions);
                waiting.take(MOST_NAMES).cloned().collect()
            }
        };
        let fitted = match &line {
            Line::Many(many) => widths(many, &named, window).fit(room.as_f32()),
            _ => words::Fitted {
                names: named.len(),
                are_others_in_short: false,
            },
        };
        let more = match &line {
            Line::Many(many) => many.more(fitted.names),
            _ => None,
        };

        let mut stops: Vec<_> = named
            .iter()
            .take(fitted.names)
            .map(|(session, _)| id_of(session))
            .collect();
        stops.extend(more.is_some().then(|| "more".into()));
        stops.extend(has_button.then(|| SHOW_ALL.into()));
        self.stops.update(cx, |roving, cx| roving.arrange(&stops, window, cx));
        let stop = |id: &ElementId, cx: &App| self.stops.read(cx).stop(id);

        let last = fitted.names.saturating_sub(1);
        let names = named
            .into_iter()
            .take(fitted.names)
            .enumerate()
            .map(|(place, (session, title))| {
                let id = id_of(&session);
                let focus = stop(&id, cx);
                let open = cx.listener(move |line, _, window, cx| line.open_session(session.clone(), window, cx));
                let link = link(id, title, focus, cx).on_click(open);
                let is_last = place == last;
                div()
                    .flex()
                    .when(is_last, |name| name.min_w_0())
                    .when(!is_last, |name| name.flex_none())
                    .child(link)
                    .when(!is_last, |name| {
                        // As far down as the text beside it, which has room for its ring above.
                        name.child(div().pt(size::FOCUS_RING_WIDTH).child(","))
                    })
            });
        let names: Vec<_> = names.collect();
        let more = more.map(|more| {
            let id = ElementId::from("more");
            let focus = stop(&id, cx);
            link(id, more, focus, cx)
                .flex_none()
                .on_click(cx.listener(|line, _, _, cx| line.open_list(cx)))
        });
        let button = has_button.then(|| {
            let (label, icon) = if self.is_open {
                (HIDE, Icon::ChevronDown)
            } else {
                (SHOW_ALL, Icon::ChevronUp)
            };
            let toggle = cx.listener(|line, _, window, cx| line.toggle_list(window, cx));
            let button = Button::new(SHOW_ALL, label, toggle)
                .trailing_icon(icon)
                .expanded(self.is_open)
                .quiet();
            match stop(&SHOW_ALL.into(), cx) {
                Some(focus) => button.track_focus(&focus),
                None => button,
            }
        });

        let count = |text: String| {
            div()
                .flex_none()
                .strong()
                .tabular_figures()
                .mr(GAP_AFTER_COUNT - GAP)
                .child(text)
        };
        let quiet = |text: String| div().text_color(colours.quiet_text).child(text);
        let waits = |text: String| {
            div()
                .flex_none()
                .strong()
                .text_color(colours.attention_text)
                .child(text)
        };
        let content = div()
            .id("running")
            .test_support()
            .role(Role::Group)
            .aria_label(spoken)
            .when(self.is_dimmed, |line| line.opacity(DIMMED))
            .relative()
            .flex()
            .items_center()
            .size_full()
            .gap(GAP)
            .pl(LEFT)
            .pr(RIGHT)
            .whitespace_nowrap();
        let content = match line {
            Line::Nothing => content.child(quiet("Nothing is running".to_owned())),
            Line::One { state, doing, .. } => content
                .child(count("1 running".to_owned()))
                .child(sign(state, cx))
                .children((state == State::Waiting).then(|| waits(format!("{}:", running::state(state)))))
                .children(names)
                .child(
                    quiet(doing)
                        .flex_none()
                        .max_w(px(420.))
                        .truncate()
                        .tabular_figures()
                        .ml(px(4.)),
                ),
            Line::Many(many) => {
                let others = if fitted.are_others_in_short {
                    many.others_in_short
                } else {
                    many.others
                };
                let is_anyone_waiting = many.waiting.is_some();
                content
                    .child(count(many.count))
                    .when_some(many.waiting, |content, waiting| {
                        content.child(sign(State::Waiting, cx)).child(waits(waiting.words))
                    })
                    .children(names)
                    .children(more)
                    .when(!others.is_empty(), |content| {
                        let others = quiet(others).min_w_0().truncate();
                        content.child(if is_anyone_waiting {
                            others.flex_none().ml(GAP_BEFORE_OTHERS - GAP)
                        } else {
                            others
                        })
                    })
            }
        };
        let roving = self.stops.clone();
        content
            .on_key_down(move |event, window, cx| {
                Roving::follow_key(&roving, &stops, Axis::Horizontal, event, window, cx);
            })
            .child(div().flex_1())
            .children(button)
            .children(self.is_open.then(|| self.list(room, window, cx)))
            .into_any_element()
    }
}

fn widths(many: &Many, named: &[(SessionKey, String)], window: &Window) -> Widths {
    let gap = GAP.as_f32();
    let plain = |text: &str| width_of_body(text, false, window).as_f32();
    let strong = |text: &str| width_of_body(text, true, window).as_f32();
    let waiting = many.waiting.as_ref().map_or("", |waiting| waiting.words.as_str());
    let others = |text: &str| {
        if text.is_empty() {
            0.
        } else {
            plain(text) + GAP_BEFORE_OTHERS.as_f32()
        }
    };
    let fixed = [
        LEFT.as_f32() + strong(&many.count),
        GAP_AFTER_COUNT.as_f32() + ICON.as_f32(),
        gap + strong(waiting),
        gap + plain(SHOW_ALL) + AROUND_BUTTON + RIGHT.as_f32(),
        SLACK,
    ];
    let more = (0..=named.len()).map(|names| many.more(names).map_or(0., |more| plain(&more) + gap));
    Widths {
        fixed: fixed.iter().sum(),
        // With the comma after all but the last.
        names: named.iter().map(|(_, title)| plain(title) + plain(",") + gap).collect(),
        more: more.collect(),
        others: others(&many.others),
        others_in_short: others(&many.others_in_short),
    }
}

/// What a session is, whatever its state and its title are.
fn id_of(session: &SessionKey) -> ElementId {
    SharedString::from(format!("{} {}", session.agent_type, session.id)).into()
}

fn sign(state: State, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let icon = match state {
        State::Waiting => Icon::Waiting,
        State::Busy => Icon::Busy,
        State::Background => Icon::Background,
        State::Idle => Icon::Idle,
        State::NotKnown => Icon::NotKnown,
    };
    let colour = if state == State::Waiting {
        colours.attention_icon
    } else {
        colours.quiet_text
    };
    icon.with_size(ICON).flex_none().text_color(colour)
}

fn link(
    id: ElementId,
    text: String,
    focus: Option<FocusHandle>,
    cx: &App,
) -> impl StatefulInteractiveElement + Styled + IntoElement + use<> {
    let colours = cx.colours();
    let text = SharedString::from(text);
    div()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(text.clone())
        .min_w_0()
        .mx(-EDGE)
        .px(EDGE - size::FOCUS_RING_WIDTH)
        .rounded(px(4.))
        .cursor_pointer()
        .focus_ring_inside(cx)
        .hover(|style| style.bg(colours.hover))
        .when_some(focus, |link, focus| link.track_focus(&focus))
        .hover_text(text.clone())
        .child(
            div()
                .truncate()
                .border_b_1()
                .border_color(colours.strong_line)
                .child(text),
        )
}

impl Render for RunningLine {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_open && window.last_input_was_keyboard() && !self.focus.contains_focused(window, cx) {
            self.close_list(cx);
        }
        let colours = cx.colours();
        let (line, bounds) = (cx.entity(), self.bounds.clone());
        div()
            .track_focus(&self.focus)
            .relative()
            .flex_none()
            .w_full()
            .h(HEIGHT)
            .border_t_1()
            .border_color(colours.hairline)
            .bg(colours.frame)
            .when(self.is_open, |line| line.key_context(LIST_CONTEXT))
            .on_action(cx.listener(|line, _: &CloseRunningList, window, cx| line.leave_list(window, cx)))
            .child(
                canvas(move |place, _, _| bounds.set(place), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(container_query(move |room, window, cx| {
                line.update(cx, |line, cx| line.content(room.width, window, cx))
            }))
    }
}
