//! What is running right now: a card for each session, and beside them what the chosen one does.

mod activity;
mod announcer;
mod board;
mod choice;
mod grid;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

use std::time::Duration;

use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, ScrollHandle,
    SharedString, StyleRefinement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use lustrum_format::counted;

use crate::{
    data::{Connection, Data, Place, Trouble},
    filter_bar::{Condition, Names, values_in_words},
    navigation::Page,
    panel_view::{DIMMED, loading, open_log_folder},
    running::{Board as Order, Running, passes, until_next_second},
    timeline::clock,
    ui::{ActiveColours, Button, Fixed, Icon, Message, Press, TwoPanes, announcement, cached},
};
use activity::Activity;
use announcer::Announcer;
use board::{Board, Card, SessionChosen, Shown};
use choice::{Choice, Ended, Moment};

const PLACE: Place = Place::Page(Page::Live);

pub struct LivePage {
    data: Data,
    order: Order,
    choice: Choice,
    announcer: Announcer,
    outline: Outline,
    /// Of the picture that the page last looked at. `None` if it has missed some since.
    subscriptions_begun: Option<usize>,
    board: Entity<Board>,
    activity: Entity<Activity>,
    panes: TwoPanes,
    press: Press,
    _next_look: Task<()>,
    _subscriptions: [Subscription; 5],
}

/// What the page itself shows, beside its two parts.
#[derive(Debug, Default, PartialEq, Eq)]
struct Outline {
    /// How many sessions are running, whether they pass the filter or not. `None` until it is known.
    all: Option<usize>,
    has_cards: bool,
    is_dimmed: bool,
    /// What a screen reader hears.
    news: SharedString,
}

impl LivePage {
    pub fn new(data: Data, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        let page = cx.entity();
        data.running
            .update(cx, |running, cx| running.follow_for(&page, PLACE, cx));
        let board = cx.new(|cx| Board::new(scroll.clone(), cx));
        let activity = cx.new(|cx| Activity::new(data.clone(), cx));
        let subscriptions = [
            cx.observe(&data.running, |page, _, cx| page.look(cx)),
            cx.observe(&data.shown, |page, _, cx| page.look(cx)),
            cx.observe(&data.filter, |page, _, cx| {
                page.look(cx);
                cx.notify();
            }),
            cx.observe(&data.connection, |page, _, cx| {
                if !page.outline.has_cards {
                    cx.notify();
                }
            }),
            cx.subscribe(&board, |page, _, SessionChosen(session), cx| {
                page.choice.choose(session.clone());
                page.look(cx);
            }),
        ];
        Self {
            data,
            order: Order::default(),
            choice: Choice::default(),
            announcer: Announcer::default(),
            outline: Outline::default(),
            subscriptions_begun: None,
            board,
            activity,
            panes: TwoPanes::new(&scroll, Fixed::Second(px(440.))).second_scrolls_itself(Fixed::First(px(300.))),
            press: Press::default(),
            _next_look: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        if !self.data.shown.read(cx).shows(PLACE, cx) {
            self.leave(cx);
            return;
        }
        // The release of the button brings the next look.
        if self.press.is_held() {
            return;
        }
        self._next_look = Task::ready(());
        let running = self.data.running.read(cx);
        let Some(picture) = running.picture().cloned() else {
            cx.notify();
            return;
        };
        let (is_followed, is_dimmed, now) = (running.is_followed(), running.is_dimmed(), running.now());
        let begun = Some(running.subscriptions_begun());
        let has_missed_some = self.subscriptions_begun != begun;
        self.subscriptions_begun = begun;
        if has_missed_some {
            self.order = Order::default();
        }

        let filter = self.data.filter.read(cx);
        let (chosen, zone) = (
            filter.chosen().clone(),
            filter.time_zone().cloned().unwrap_or(TimeZone::UTC),
        );
        let find = |session: &_| picture.sessions.get(session).map(|pictured| &pictured.summary);
        let is_passing = |running: &Running| find(&running.session).is_some_and(|session| passes(&chosen, session));
        let mut summaries = picture.sessions.values().map(|pictured| &pictured.summary);
        let has_calls = summaries.any(|session| passes(&chosen, session));
        let (mut sessions, next) = self.order.look(&picture, now, has_calls);
        if is_followed {
            let news = self.announcer.look(&sessions, is_passing);
            if self.outline.news.as_ref() != news {
                self.outline.news = news.to_owned().into();
                cx.notify();
            }
        }
        sessions.retain(is_passing);
        self.choice.renew(&Moment {
            shown: &sessions,
            find: &find,
            filter: &chosen,
            is_now: is_followed,
            ended_at: (!has_missed_some).then_some(now),
        });

        let mut cards: Vec<_> = sessions
            .into_iter()
            .map(|running| Card { running, ended: None })
            .collect();
        let ended = self.choice.ended();
        let ended = ended.map(|(running, ended)| (running.clone(), ended_words(ended, &zone)));
        cards.extend(ended.clone().map(|(running, ended)| Card {
            running,
            ended: Some(ended),
        }));
        // A picture from before chooses nothing, but its first session is shown all the same.
        let first = cards.first().map(|card| &card.running.session);
        let beside = first.map(|first| self.choice.session().unwrap_or(first)).cloned();
        let is_counting = self.activity.update(cx, |activity, cx| {
            activity.use_zone(&zone, cx);
            if let Some((_, ended)) = ended {
                activity.end(ended.into(), is_dimmed, cx);
            } else if let Some(session) = beside.as_ref().and_then(|beside| picture.sessions.get(beside)) {
                activity.show(session, now, is_dimmed, cx);
            }
            activity.is_counting()
        });
        let outline = Outline {
            all: Some(picture.sessions.len()),
            has_cards: !cards.is_empty(),
            is_dimmed,
            news: self.outline.news.clone(),
        };
        if self.outline != outline {
            self.outline = outline;
            cx.notify();
        }
        let shown = Shown {
            cards,
            chosen: beside,
            is_dimmed,
        };
        self.board.update(cx, |board, cx| board.show(shown, cx));

        let next_second = (is_counting && self.outline.has_cards)
            .then(|| Duration::from_millis(until_next_second(now).unsigned_abs()));
        if let Some(next) = next.into_iter().chain(next_second).min().filter(|_| is_followed) {
            let timer = cx.background_executor().timer(next);
            self._next_look = cx.spawn(async move |page, cx| {
                timer.await;
                let _ = page.update(cx, Self::look);
            });
        }
    }

    /// Nobody can see the page. A session that is opened from it doesn't count as leaving it.
    fn leave(&mut self, cx: &mut Context<Self>) {
        self._next_look = Task::ready(());
        self.subscriptions_begun = None;
        self.press.forget();
        self.announcer.forget();
        self.outline.news = SharedString::default();
        if self.data.navigation.read(cx).page() != Page::Live {
            self.choice.leave_page();
        }
    }

    fn parts(&self) -> impl IntoElement + use<> {
        let (board, activity) = (self.board.clone(), self.activity.clone());
        self.panes.show(
            move |pane, window, cx| {
                let height = board.read(cx).shown().grid(pane.width).height();
                let style = StyleRefinement::default().w_full().h(px(height));
                cached(board.into(), style, window)
            },
            move |_, window, _| cached(activity.into(), StyleRefinement::default().size_full(), window),
        )
    }

    /// Why there is nothing to see, and what helps.
    fn message(&self, cx: &App) -> AnyElement {
        let is_dimmed = self.data.running.read(cx).is_dimmed();
        let is_known = self.outline.all.is_some() && !is_dimmed;
        if let Some(trouble) = self.data.connection.read(cx).trouble().filter(|_| !is_known) {
            return self.trouble(trouble, cx);
        }
        let message = match self.outline.all {
            None if is_dimmed => return loading(cx).into_any_element(),
            None => return div().into_any_element(),
            Some(0) => Message::new(
                Icon::Live,
                "Nothing is running",
                "Sessions show up here as soon as Claude Code starts one.",
            )
            .into_any_element(),
            Some(all) => self.nothing_passes(all, cx),
        };
        div()
            .size_full()
            .when(is_dimmed, |old| old.opacity(DIMMED))
            .child(message)
            .into_any_element()
    }

    fn trouble(&self, trouble: &Trouble, cx: &App) -> AnyElement {
        let connection = self.data.connection.clone();
        let again = Button::new("try-again", "Try again", move |_, _, cx| {
            connection.update(cx, Connection::try_again);
        });
        Message::new(Icon::Unreachable, trouble.what.clone(), trouble.next_step.clone())
            .icon_colour(cx.colours().failure_mark)
            .child(again)
            .children(trouble.is_in_log.then(|| open_log_folder(&self.data)))
            .into_any_element()
    }

    fn nothing_passes(&self, all: usize, cx: &App) -> AnyElement {
        let chosen = self.data.filter.read(cx).chosen();
        let names = Names {
            projects: self.data.project_names.read(cx),
            ..Names::default()
        };
        let labels = |condition: Condition| {
            let named = condition.named(chosen, &names);
            values_in_words(&named.into_iter().map(|named| named.label).collect::<Vec<_>>())
        };
        let are = |others: &str| {
            let is = if all == 1 { "is" } else { "are" };
            format!("{} {is} running{others}.", counted(all as u64, "session"))
        };
        let is_known = !chosen.projects.contains(&None);
        let (title, text, button) = match (chosen.projects.is_empty(), chosen.sources.is_empty()) {
            (false, true) if is_known => (
                format!("Nothing is running in {}", labels(Condition::Project)),
                are(" in other projects"),
                "Show all projects",
            ),
            (true, false) => (
                format!("Nothing is running in {}", labels(Condition::Source)),
                are(" in other sources"),
                "Show all sources",
            ),
            _ => (
                "Nothing that is running passes the filters".to_owned(),
                are(""),
                "Clear filters",
            ),
        };
        let filter = self.data.filter.clone();
        let clear = Button::new("clear-filters", button, move |_, _, cx| {
            filter.update(cx, |filter, cx| {
                filter.change(
                    |chosen| Condition::of(Page::Live).iter().for_each(|shown| shown.clear(chosen)),
                    cx,
                );
            });
        });
        Message::new(Icon::Live, title, text).child(clear).into_any_element()
    }
}

fn ended_words(ended: Ended, zone: &TimeZone) -> String {
    ended.at.map_or_else(
        || "Ended".to_owned(),
        |at| format!("Ended {}", clock(at, zone, "%H:%M")),
    )
}

impl Render for LivePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = cx.entity();
        let content = if self.outline.has_cards {
            self.parts().into_any_element()
        } else {
            self.message(cx)
        };
        let whole = div()
            .id("live")
            .relative()
            .size_full()
            .child(content)
            .child(announcement("live-news", self.outline.news.clone()));
        self.press.track(whole, move |_, cx| page.update(cx, Self::look))
    }
}
