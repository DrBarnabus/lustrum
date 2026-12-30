//! A card for each running session, in the groups that they are in.

use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, EventEmitter, InteractiveElement, IntoElement, ParentElement,
    Pixels, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    base::TestTextExt, container_query, div, prelude::FluentBuilder, px, transparent_black,
};
use lustrum_format::{count, counted, exact_count, money, one_line};
use lustrum_model::SessionKey;

use super::grid::{
    CARD_HEIGHT, GAP, GAP_BELOW_HEADING, GAP_BETWEEN_GROUPS, Grid, HEADING_HEIGHT, PADDING, PADDING_ABOVE, Step,
};
use crate::{
    panel_view::DIMMED,
    running::{self, Running, SIGN, State, id_of, sign},
    ui::{ActiveColours, HoverText, Icon, Roving, TextStyles, focus_ring_around_rounded, scroll_on_focus},
    wording::{cost, exact_cost},
};

const RADIUS: Pixels = px(8.);
const GAP_AFTER_SIGN: Pixels = px(6.);

pub struct Board {
    shown: Shown,
    /// Of the page, which scrolls to what gets the focus.
    scroll: ScrollHandle,
    stops: Entity<Roving>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub cards: Vec<Card>,
    pub chosen: Option<SessionKey>,
    pub is_dimmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub running: Running,
    /// That and when the session has ended, if it has.
    pub ended: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Waiting,
    Busy,
    Idle,
    NotKnown,
    Ended,
}

impl Group {
    fn of(card: &Card) -> Self {
        match card.running.group {
            _ if card.ended.is_some() => Self::Ended,
            State::Waiting => Self::Waiting,
            State::Busy | State::Background => Self::Busy,
            State::Idle => Self::Idle,
            State::NotKnown => Self::NotKnown,
        }
    }

    fn heading(self, cards: usize) -> String {
        let number = exact_count(cards as u64);
        let is = match (self, cards) {
            (Self::Waiting, 1) => "waits for you",
            (Self::Waiting, _) => "wait for you",
            (Self::Busy, _) => "busy",
            (Self::Idle, _) => "idle",
            (Self::NotKnown, _) => "not known",
            (Self::Ended, _) => "ended",
        };
        format!("{number} {is}")
    }
}

pub struct SessionChosen(pub SessionKey);

impl EventEmitter<SessionChosen> for Board {}

impl Shown {
    fn groups(&self) -> Vec<(Group, &[Card])> {
        let groups = self.cards.chunk_by(|one, other| Group::of(one) == Group::of(other));
        groups
            .filter_map(|cards| Some((Group::of(cards.first()?), cards)))
            .collect()
    }

    pub fn grid(&self, width: Pixels) -> Grid {
        Grid::new(width.as_f32(), self.groups().iter().map(|(_, cards)| cards.len()))
    }
}

impl Board {
    pub fn new(scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        Self {
            shown: Shown::default(),
            scroll,
            stops: cx.new(|_| Roving::default()),
        }
    }

    pub fn shown(&self) -> &Shown {
        &self.shown
    }

    pub fn show(&mut self, shown: Shown, cx: &mut Context<Self>) {
        if self.shown != shown {
            self.shown = shown;
            cx.notify();
        }
    }

    fn content(&mut self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let grid = self.shown.grid(width);
        let ids: Vec<_> = self
            .shown
            .cards
            .iter()
            .map(|card| id_of(&card.running.session))
            .collect();
        self.stops.update(cx, |stops, cx| stops.arrange(&ids, window, cx));
        let groups = self.shown.groups().into_iter().map(|(group, cards)| {
            let heading = SharedString::from(group.heading(cards.len()));
            let cards: Vec<_> = cards.iter().filter_map(|card| self.card(card, window, cx)).collect();
            div()
                .id(("group", group as usize))
                .test_support()
                .role(Role::Group)
                .aria_label(heading.clone())
                .flex()
                .flex_col()
                .gap(px(GAP_BELOW_HEADING))
                .child(
                    div()
                        .h(px(HEADING_HEIGHT))
                        .strong()
                        .when(group == Group::Waiting, |text| {
                            text.text_color(cx.colours().attention_text)
                        })
                        .child(heading),
                )
                .child(div().grid().grid_cols(grid.columns as u16).gap(px(GAP)).children(cards))
        });
        let groups: Vec<_> = groups.collect();
        let stops = self.stops.clone();
        div()
            .id("board")
            .test_support()
            .role(Role::ListBox)
            .aria_label("Running sessions")
            .w_full()
            .flex()
            .flex_col()
            .px(px(PADDING))
            .py(px(PADDING_ABOVE))
            .gap(px(GAP_BETWEEN_GROUPS))
            .when(self.shown.is_dimmed, |board| board.opacity(DIMMED))
            .on_key_down(move |event, window, cx| {
                let step = Step::of_key(&event.keystroke.key).filter(|_| !event.keystroke.modifiers.modified());
                let Some(step) = step else { return };
                cx.stop_propagation();
                let from = ids.iter().position(|id| stops.read(cx).is_current(id));
                if let Some(from) = from {
                    let by = grid.step(from, step) as isize - from as isize;
                    Roving::go_by(&stops, &ids, by, window, cx);
                }
            })
            .children(groups)
    }

    fn card(&self, card: &Card, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let running = &card.running;
        let id = id_of(&running.session);
        let focus = self.stops.read(cx).stop(&id)?;
        let colours = cx.colours();
        let has_ended = card.ended.is_some();
        let is_chosen = self.shown.chosen.as_ref() == Some(&running.session);
        let is_waiting = running.state == State::Waiting && !has_ended;
        let border = match (is_waiting, is_chosen) {
            (true, _) => colours.attention_icon,
            (false, true) => transparent_black(),
            (false, false) => colours.hairline,
        };
        let title = SharedString::from(running::title(running.title.as_deref()));
        let session = running.session.clone();
        let number = |text: String, least_width| {
            div()
                .flex_none()
                .min_w(least_width)
                .pl(px(6.))
                .text_right()
                .tabular_figures()
                .child(text)
        };
        let numbers = div()
            .flex()
            .label()
            .text_color(colours.quiet_text)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .distinct_letters()
                    .child(model(running).unwrap_or_else(|| "Model not known".to_owned())),
            )
            .child(number(
                running.context_tokens.map_or_else(|| "-".to_owned(), count),
                px(40.),
            ))
            .child(
                number(
                    running.cost.map_or_else(|| "-".to_owned(), |spent| cost(spent, money)),
                    px(54.),
                )
                .when(!has_ended, |cost| cost.text_color(colours.text)),
            );
        let element = div()
            .id(id)
            .test_support()
            .role(Role::ListBoxOption)
            .aria_label(spoken(card))
            .aria_description(description(card))
            .aria_selected(is_chosen)
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .h(px(CARD_HEIGHT))
            .px(px(11.))
            .py(px(9.))
            .border_1()
            .border_color(border)
            .rounded(RADIUS)
            .cursor_pointer()
            .track_focus(&focus)
            .when(is_chosen, |card| card.bg(colours.accent_tint))
            .when(!is_chosen, |card| card.hover(|style| style.bg(colours.hover)))
            .when(has_ended, |card| card.text_color(colours.quiet_text))
            .hover_details(title.clone(), details(card))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SessionChosen(session.clone()))))
            .child(div().strong().truncate().child(title))
            .child(quiet(project(running), cx))
            .child(state_line(card, is_waiting, cx))
            .children(subagents(card).map(|text| quiet(text, cx).pl(SIGN + GAP_AFTER_SIGN)))
            .child(div().flex_1())
            .child(numbers)
            .children(focus_ring_around_rounded(&focus, RADIUS, window, cx))
            .child(scroll_on_focus(&focus, &self.scroll, window, cx));
        Some(element.into_any_element())
    }
}

fn quiet(text: String, cx: &App) -> Div {
    div().label().text_color(cx.colours().quiet_text).truncate().child(text)
}

fn state_line(card: &Card, is_waiting: bool, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let running = &card.running;
    let (doing, seconds) = doing(card);
    let sign = if card.ended.is_some() {
        Icon::Check
            .with_size(SIGN)
            .flex_none()
            .text_color(colours.quiet_text)
            .into_any_element()
    } else {
        sign(running.state, cx).into_any_element()
    };
    div()
        .flex()
        .items_center()
        .gap(GAP_AFTER_SIGN)
        .mt(px(8.))
        .whitespace_nowrap()
        .when(is_waiting, |line| line.strong().text_color(colours.attention_text))
        .child(sign)
        .child(
            div()
                .flex()
                .min_w_0()
                .child(div().min_w_0().truncate().child(doing))
                .children(seconds.map(|seconds| {
                    let text = SharedString::from(format!(", {}", running::counting(seconds)));
                    div().flex_none().tabular_figures().child(text.clone()).test_text(text)
                })),
        )
}

/// What a session does, and for how many seconds, if that is known.
fn doing(card: &Card) -> (String, Option<u64>) {
    let running = &card.running;
    let words = match (&card.ended, running.state, &running.call) {
        (Some(ended), ..) => ended,
        (None, State::Busy, Some(call)) => return (call.name.clone(), call.seconds),
        (None, State::Busy, None) => "Working",
        (None, State::Background, _) => "Command in the background",
        (None, State::NotKnown, _) => "State not known",
        (None, state @ (State::Waiting | State::Idle), _) => running::state(state),
    };
    (words.to_owned(), None)
}

fn project(running: &Running) -> String {
    let project = running.project.as_ref();
    project.map_or_else(
        || "Project not known".to_owned(),
        |project| one_line(&project.display_name).into_owned(),
    )
}

fn model(running: &Running) -> Option<String> {
    running.model.as_deref().map(|model| one_line(model).into_owned())
}

/// `None` as well for an idle session, which can have some that nobody can tell from those that have stopped.
fn subagents(card: &Card) -> Option<String> {
    let running = &card.running;
    let is_silent = running.subagents == 0 || running.state == State::Idle || card.ended.is_some();
    (!is_silent).then(|| format!("{} at work", counted(running.subagents, "subagent")))
}

/// Without what changes all the time, because a screen reader reads the name of the current card out again.
fn spoken(card: &Card) -> String {
    let running = &card.running;
    let state = card.ended.as_deref().unwrap_or_else(|| match running.state {
        State::NotKnown => "State not known",
        state => running::state(state),
    });
    format!(
        "{}. {state}. {}",
        running::title(running.title.as_deref()),
        project(running)
    )
}

fn details(card: &Card) -> Vec<(SharedString, SharedString)> {
    let running = &card.running;
    let path = running.project.as_ref().map(|project| match &project.host {
        Some(host) => format!("{} on {host}", project.root_path),
        None => project.root_path.clone(),
    });
    let state = card
        .ended
        .clone()
        .unwrap_or_else(|| running::state(running.state).to_owned());
    let call = running.call.as_ref().filter(|_| card.ended.is_none());
    let context = running.context_tokens;
    let details = [
        ("State", Some(state)),
        ("Project", path.map(|path| one_line(&path).into_owned())),
        ("Current call", call.map(|call| call.name.clone())),
        ("Subagents", subagents(card)),
        ("Model", model(running)),
        (
            "Context",
            context.map(|tokens| format!("{} tokens", exact_count(tokens))),
        ),
        ("Cost so far", running.cost.map(exact_cost)),
    ];
    let known = details.into_iter().filter_map(|(label, value)| Some((label, value?)));
    known.map(|(label, value)| (label.into(), value.into())).collect()
}

fn description(card: &Card) -> String {
    let details = details(card).into_iter().skip(2);
    details
        .map(|(label, value)| format!("{label}: {value}"))
        .collect::<Vec<_>>()
        .join(". ")
}

impl Render for Board {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = cx.entity();
        container_query(move |room, window, cx| board.update(cx, |board, cx| board.content(room.width, window, cx)))
    }
}
