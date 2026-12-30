//! Follows a case to its end, and looks on the way whether everything is as the history says.

use std::collections::BTreeMap;

use gpui_kit::{Pixels, TestAppContext, point, px};
use lustrum_app::data::Chosen;
use lustrum_format::{count, counted, duration, exact_count, money, percentage};
use lustrum_model::{DateRange, Filter, SessionPage, StackBy};

use crate::{
    analytics::{Analytics, now},
    app::{App, Hand, name},
    cases::{BUSY, COST, Case, End, From, Number, WAITING},
    history::{Said, history},
};

/// Of the ring around a mark.
const BELOW_MARK: Pixels = px(4.);
/// In the timeline.
const GAP_AFTER_LABELS: Pixels = px(4.);

pub struct Walk {
    pub app: App,
    pub analytics: Analytics,
    history: Vec<Said>,
    stack_by: StackBy,
}

fn sum(said: &[Said], amount: impl Fn(&Said) -> u64) -> u64 {
    said.iter().map(amount).sum()
}

/// The input, the cache reads and the known cost of each session in the list.
fn numbers_of(page: &SessionPage) -> BTreeMap<&str, [u64; 3]> {
    let rows = page.rows.iter().map(|row| {
        let (tokens, cost) = (row.usage.tokens, row.usage.cost);
        let numbers = [tokens.input, tokens.cache_read, cost.nanodollars.unwrap_or(0)];
        (row.session.id.as_str(), numbers)
    });
    rows.collect()
}

/// The filter without each end of its dates, without each other condition, and without each value of those that have
/// several.
fn each_with_a_loss(filter: &Filter) -> Vec<Filter> {
    fn losses<T>(filter: &Filter, values: fn(&mut Filter) -> &mut Vec<T>) -> Vec<Filter> {
        let mut losses = Vec::new();
        for at in 0..values(&mut filter.clone()).len() {
            let mut without_one = filter.clone();
            values(&mut without_one).remove(at);
            losses.push(without_one);
            let mut without_any = filter.clone();
            values(&mut without_any).clear();
            losses.push(without_any);
        }
        losses.dedup();
        losses
    }
    let with_dates = |dates| Filter {
        dates,
        ..filter.clone()
    };
    let DateRange { first, last } = filter.dates;
    let mut dates = vec![with_dates(DateRange { first: None, last })];
    // Nothing is after today.
    if last < Some("2026-12-29".parse().unwrap()) {
        dates.push(with_dates(DateRange { first, last: None }));
    }
    [
        dates,
        losses(filter, |filter| &mut filter.projects),
        losses(filter, |filter| &mut filter.models),
        losses(filter, |filter| &mut filter.branches),
        losses(filter, |filter| &mut filter.weekdays),
        losses(filter, |filter| &mut filter.hours),
        losses(filter, |filter| &mut filter.threads),
    ]
    .concat()
}

impl Walk {
    pub async fn begin(hand: Hand, cx: &mut TestAppContext) -> Self {
        let history = history();
        let analytics = Analytics::over(&history, WAITING, BUSY);
        Self {
            app: App::open(&analytics, hand, cx).await,
            analytics,
            history,
            stack_by: StackBy::Model,
        }
    }

    fn those(&self, is_wanted: impl Fn(&Said) -> bool) -> Vec<Said> {
        self.history.iter().filter(|said| is_wanted(said)).cloned().collect()
    }

    pub fn follow(&mut self, case: &Case) {
        self.go_to_overview(case);
        let shown = self.follow_from(case.from);
        let behind = self.those(case.belongs);
        let is_running = matches!(case.from, From::Running(_) | From::Card(_));
        if !is_running {
            if let From::Row(..) = case.from {
                assert_eq!(self.app.page(), "Overview", "{shown}");
                self.app.follow("Headline numbers", "Cost", "right");
            }
            assert_eq!(self.app.page(), "Sessions", "{shown}");
            self.check_sessions(&shown, &behind);
            self.check_number(case, &shown);
        }
        if case.ends_at == End::EmptyList {
            let said = name(&self.app.find("message"));
            assert!(said.contains("only went on working then"), "{shown}: {said}");
            return;
        }
        let with_call = behind.iter().rfind(|said| said.call.is_some());
        let wanted = with_call.or(behind.last()).expect("something is behind it");
        if !is_running {
            let row = format!("{}. ", wanted.session);
            self.app.follow("session-body", &row, "down");
        }
        assert_eq!(self.app.page(), "Session", "{shown}");
        assert_eq!(name(&self.app.find("title")), wanted.session, "{shown}");
        assert_eq!(with_call.is_some(), case.ends_at == End::ToolCall, "{shown}");
        if with_call.is_some() {
            self.select_call_of(wanted);
        }
    }

    fn go_to_overview(&mut self, case: &Case) {
        let choose = case.chosen;
        self.app.change_filter(|chosen| {
            *chosen = Chosen::default();
            choose(chosen);
        });
        self.app.press_with_main_modifier("1");
        if self.stack_by != case.stack_by {
            self.stack_by = case.stack_by;
            let choice = match case.stack_by {
                StackBy::Model => "Model",
                StackBy::Project => "Project",
            };
            let choice = self.app.named("stack-by", choice);
            self.app.click_at(choice.bounds().center());
        }
    }

    /// Returns the name of what was followed.
    fn follow_from(&mut self, from: From) -> String {
        let (group, start, next) = match from {
            From::Headline(start) => ("Headline numbers", start, "right"),
            From::Legend(start) => ("cost-legend", start, "right"),
            From::Row(table, start) => (table, start, "down"),
            From::Running(start) => ("running", start, "right"),
            From::Card(start) => {
                self.app.follow("running", "Show all", "right");
                assert_eq!(self.app.page(), "Live");
                let card = self.app.follow("board", start, "right");
                self.app.follow("chosen", "Open session", "right");
                return card;
            }
            From::Mark(chart, key, start) => return self.follow_mark(from, chart, key, start),
            From::PartOfBar(start) => return self.follow_mark(from, COST, "up", start),
        };
        self.app.follow(group, start, next)
    }

    /// The names and places of marks are only told while the keyboard is on them, so the mouse needs it to find them.
    fn follow_mark(&mut self, from: From, chart: &str, key: &str, start: &str) -> String {
        let mark = self.app.go_to_mark(chart, key, start);
        match self.app.hand {
            Hand::Keyboard => self.app.enter(),
            Hand::Mouse => {
                let ring = mark.bounds();
                let y = match from {
                    // Its parts are in front of it.
                    From::Mark(COST, ..) => ring.top() - px(1.),
                    // The lowest are thinner than their rings, but always end where their rings do.
                    _ => ring.bottom() - BELOW_MARK - px(1.),
                };
                self.app.click_at(point(ring.center().x, y));
            }
        }
        name(&mark)
    }

    /// Whether the list has exactly the messages behind the number. The input of each session says which they are.
    fn check_sessions(&mut self, shown: &str, behind: &[Said]) {
        let mut wanted: BTreeMap<&str, [u64; 3]> = BTreeMap::new();
        for said in behind {
            let numbers = wanted.entry(&said.session).or_default();
            for (number, more) in numbers
                .iter_mut()
                .zip([said.input, said.cache_read, said.nanodollars()])
            {
                *number += more;
            }
        }
        let (request, page) = self.analytics.sessions();
        assert_eq!(numbers_of(&page), wanted, "{shown}");
        if !wanted.is_empty() {
            let line = name(&self.app.find("session-count"));
            assert_eq!(line, counted(wanted.len() as u64, "session"), "{shown}");
        }
        for session in wanted.keys() {
            self.app.named("session-body", &format!("{session}. "));
        }
        for filter in each_with_a_loss(&request.filter) {
            let others = self.analytics.sessions_under(filter.clone());
            assert_ne!(
                numbers_of(&others),
                wanted,
                "{shown}: the history can't tell its filter from {filter:?}"
            );
        }
    }

    /// Whether what was followed says as much as there is behind it.
    fn check_number(&mut self, case: &Case, shown: &str) {
        let within = self.those(case.counts);
        let (_, sessions) = self.analytics.sessions();
        let number = match case.number {
            Number::Cost => {
                let unpriced = within.iter().filter(|said| !said.has_price()).count();
                let is_part = unpriced > 0 && unpriced < within.len();
                assert_eq!(shown.contains("≥ ") || shown.contains("at least "), is_part, "{shown}");
                match case.from {
                    _ if unpriced < within.len() => money(sum(&within, Said::nanodollars)),
                    From::Row(..) => "No price".to_owned(),
                    _ => format!("{} tokens without a known price", count(sum(&within, Said::tokens))),
                }
            }
            Number::Tokens => count(sum(&within, Said::tokens)),
            Number::Sessions => exact_count(sessions.total),
            Number::CacheHitRate => {
                let share = sum(&within, |said| said.cache_read) as f64 / sum(&within, Said::tokens) as f64;
                percentage(Some(share))
            }
            Number::ActiveTime(expected) => expected.to_owned(),
            Number::AtOnce(1) => ", 1 session".to_owned(),
            Number::AtOnce(expected) => format!(", {expected} sessions at once"),
        };
        assert!(shown.contains(&number), "{number} isn't in {shown}");
    }

    fn select_call_of(&mut self, said: &Said) {
        let call = said.call.as_ref().unwrap();
        let title = format!("Read, {}. ", call.file);
        let thread = match &said.subagent {
            None => "Main thread",
            Some(kind) => kind.as_deref().unwrap_or("Subagent"),
        };
        match self.app.hand {
            Hand::Keyboard => self.app.go_to_call(said.subagent.is_some(), &title),
            Hand::Mouse => {
                let of_session = self.those(|other| other.session == said.session);
                let start = of_session.iter().map(|said| said.at).min().unwrap();
                let ended_at = of_session
                    .iter()
                    .filter_map(|said| Some(said.call.as_ref()?.ended_at))
                    .max();
                let is_running = [WAITING, BUSY].contains(&said.session.as_str());
                let end = if is_running { now() } else { ended_at.unwrap() };
                let middle = i64::midpoint(call.started_at, call.ended_at);
                let share = (middle - start) as f32 / (end - start) as f32;

                let label = self.app.named("timeline-lanes", &format!("{thread}. Started")).bounds();
                let left = label.right() + GAP_AFTER_LABELS;
                let width = self.app.find("timeline-lanes").bounds().right() - left;
                self.app.click_at(point(left + width * share, label.center().y));
            }
        }
        let selected = name(&self.app.find("selected"));
        let took = duration(call.ended_at.abs_diff(call.started_at));
        for part in [
            title,
            format!("Thread: {thread}. "),
            format!("Took: {took}. "),
            "Result: 2.0 KB".to_owned(),
        ] {
            assert!(selected.contains(&part), "{part} isn't in {selected}");
        }
    }
}
