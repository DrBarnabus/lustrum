mod list;
mod rules;
#[cfg(test)]
mod tests;
mod trends;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, Role, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, TestSupportExt, Window,
    container_query, div, point, prelude::FluentBuilder, px,
};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use lustrum_model::{Efficiency, EfficiencyRequest, Filter, Finding, Rule};

use crate::{
    data::{Chosen, Content, Data, Panel, Place, Trouble},
    filter_bar::{Lacking, is_history_importing, nothing_passes},
    navigation::{Navigation, Opening, Page},
    panel_view::{DIMMED, panel_view, trouble_line},
    ui::{
        ActiveColours, Icon, KeptPlace, LinkList, ListRows, Message, Roving, RowBounds, TextStyles, said, scroll_area,
        size,
    },
};
use list::Listed;
use rules::{Choose, Totals};
use trends::Trends;

/// Of the page. With less, the findings are below the rules, and the trends have fewer words.
const LEAST_WIDTH_SIDE_BY_SIDE: Pixels = px(1100.);
const RULES_WIDTH: Pixels = px(394.);
const GAP_BELOW_TRENDS: Pixels = px(28.);
const GAP_IF_NARROW: Pixels = px(24.);
/// How far a row reaches beyond its text.
const EDGE: Pixels = px(6.);
const FINDING_HEIGHT: Pixels = px(46.);
const NONE_HEIGHT: Pixels = px(150.);

pub struct EfficiencyPage {
    data: Data,
    panel: Entity<Panel<EfficiencyRequest>>,
    /// `None` for the findings of all rules.
    rule: Option<Rule>,
    shown: Option<Shown>,
    place_in_list: KeptPlace<ListOf>,
    row_bounds: RowBounds,
    stops: Entity<Roving>,
    /// Has the focus once the finding that had it was the last to go.
    list_focus: FocusHandle,
    is_importing: bool,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 3],
}

struct Shown {
    chosen: Chosen,
    question: Rc<EfficiencyRequest>,
    value: Rc<Efficiency>,
    zone: TimeZone,
    /// When the answer came.
    today: Option<Date>,
    listed: Vec<Listed>,
    /// `None` if nobody knows the time zone of the filter here.
    trends: Option<Trends>,
}

/// What the findings that are listed have in common.
struct ListOf {
    chosen: Chosen,
    rule: Option<Rule>,
}

impl PartialEq for ListOf {
    fn eq(&self, other: &Self) -> bool {
        self.rule == other.rule && self.chosen.means_the_same_as(&other.chosen)
    }
}

impl EfficiencyPage {
    pub fn new(data: Data, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        let question = |filter: &Filter| EfficiencyRequest { filter: filter.clone() };
        let panel = data.panel(Place::Page(Page::Efficiency), question, cx);
        let subscriptions = [
            cx.observe(&panel, |page, _, cx| {
                page.follow_answer(cx);
                cx.notify();
            }),
            cx.observe(&data.connection, |_, _, cx| cx.notify()),
            cx.observe(&data.status, |page, _, cx| {
                let is_importing = is_history_importing(&page.data, cx);
                if std::mem::replace(&mut page.is_importing, is_importing) != is_importing {
                    cx.notify();
                }
            }),
        ];
        Self {
            is_importing: is_history_importing(&data, cx),
            data,
            panel,
            rule: None,
            shown: None,
            place_in_list: KeptPlace::default(),
            row_bounds: RowBounds::default(),
            stops: cx.new(|_| Roving::default()),
            list_focus: cx.focus_handle(),
            scroll,
            _subscriptions: subscriptions,
        }
    }

    fn follow_answer(&mut self, cx: &mut Context<Self>) {
        let Content::Value { question, value, .. } = self.panel.read(cx).content(cx) else {
            return;
        };
        if self.shown.as_ref().is_some_and(|shown| Rc::ptr_eq(&shown.value, value)) {
            return;
        }
        let (question, value) = (question.clone(), value.clone());
        // Only the answer to what is chosen now ever arrives.
        let chosen = self.data.filter.read(cx).chosen().clone();
        let is_same_choice = |shown: &Shown| shown.chosen.means_the_same_as(&chosen);
        if !self.shown.as_ref().is_none_or(is_same_choice) {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        let earlier = self.shown.take().and_then(|shown| shown.trends);
        let now = self.data.now();
        let trends = Trends::renewed(earlier, &question, &value, now, cx);
        let zone = TimeZone::get(&question.filter.time_zone).unwrap_or(TimeZone::UTC);
        let today = Timestamp::from_millisecond(now).ok();
        let today = today.map(|now| zone.to_datetime(now).date());
        self.shown = Some(Shown {
            listed: list::listed(&value, self.rule, &zone, today),
            zone,
            today,
            trends: trends
                .inspect_err(|error| tracing::error!("could not draw the trends: {error}"))
                .ok(),
            chosen,
            question,
            value,
        });
    }

    fn choose(&mut self, rule: Option<Rule>, cx: &mut Context<Self>) {
        self.rule = rule;
        if let Some(shown) = &mut self.shown {
            shown.listed = list::listed(&shown.value, rule, &shown.zone, shown.today);
        }
        cx.notify();
    }

    /// Has to be called before the list is drawn.
    fn follow_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let list = ListRows {
            of: ListOf {
                chosen: shown.chosen.clone(),
                rule: self.rule,
            },
            rows: shown.listed.iter().map(|listed| listed.id.clone().into()).collect(),
            controls: 0,
            bounds: self.row_bounds.clone(),
            stops: self.stops.clone(),
        };
        let focused = self.stops.read(cx).current();
        if list.rows.is_empty() && focused.is_some_and(|finding| finding.is_focused(window)) {
            self.list_focus.focus(window, cx);
        }
        self.place_in_list
            .follow(vec![list], FINDING_HEIGHT, &self.scroll, window, cx);
    }

    fn content(&mut self, width: Pixels, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let is_wide = width >= LEAST_WIDTH_SIDE_BY_SIDE;
        let rules_width = if is_wide {
            RULES_WIDTH
        } else {
            width - size::PAGE_PADDING * 2.
        };
        let page = cx.entity();
        let choose: Choose = Rc::new(move |rule, cx| page.update(cx, |page, cx| page.choose(rule, cx)));
        let rules = rules::table(&shown.value, self.rule, rules_width, &self.scroll, &choose, cx);
        let both = div()
            .id("rules-and-findings")
            .flex()
            .flex_none()
            .when(!is_wide, |both| both.flex_col().gap(GAP_IF_NARROW))
            .when(is_wide, |both| both.items_start().gap(size::COLUMN_GAP + EDGE))
            .child(div().flex_none().w(rules_width).child(rules))
            .child(
                div()
                    .min_w_0()
                    .when(is_wide, Styled::flex_1)
                    .child(self.findings(shown, window, cx)),
            );
        let page = div()
            .id("efficiency-scroll")
            .flex()
            .flex_col()
            .gap(if is_wide { GAP_BELOW_TRENDS } else { GAP_IF_NARROW })
            .px(size::PAGE_PADDING)
            .pt(px(20.))
            .pb(size::PAGE_PADDING)
            .children(shown.trends.as_ref().map(|trends| trends.view(is_wide, cx)))
            .child(both);
        scroll_area(&self.scroll, page).into_any_element()
    }

    fn findings(&self, shown: &Shown, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let quiet = cx.colours().quiet_text;
        let name = match self.rule {
            None => "Findings".to_owned(),
            rule => format!("Findings: {}", rules::name(rule)),
        };
        let section = div()
            .id("findings-of-rule")
            .test_support()
            .role(Role::Group)
            .aria_label(name.clone())
            .track_focus(&self.list_focus);
        let total = Totals::of(&shown.value, self.rule).findings;
        if total == 0 {
            let filter = &shown.question.filter;
            let (title, text) = list::none_words(&shown.value, self.rule, filter, self.is_importing);
            let message = Message::new(Icon::Efficiency, title, text);
            return section.child(div().h(NONE_HEIGHT).child(message));
        }
        let links = shown.listed.iter().map(|listed| {
            let navigation = self.data.navigation.clone();
            listed.link(move |finding, cx| open(finding, &navigation, cx))
        });
        let links = LinkList::new("findings", name, links, &self.scroll)
            .stops(&self.stops)
            .lines(window.pixel_snap(FINDING_HEIGHT), EDGE);
        let head = div()
            .flex()
            .items_center()
            .h(size::TABLE_HEAD_HEIGHT)
            .gap(px(12.))
            .label()
            .text_color(quiet)
            .child(said(list::order_words(self.rule)).flex_1().min_w_0().truncate())
            .child(said(list::how_many(total)).flex_none());
        let more = list::more_than_listed(total, shown.listed.len()).map(|more| {
            said(more)
                .mt(px(8.))
                .pt(px(8.))
                .border_t_1()
                .border_color(cx.colours().hairline)
                .text_color(quiet)
        });
        section
            .child(head)
            .child(div().relative().child(links).child(self.row_bounds.measure()))
            .children(more)
    }
}

fn open(finding: &Finding, navigation: &Entity<Navigation>, cx: &mut App) {
    let (session, opening) = (finding.session.clone(), Opening::Finding(finding.clone()));
    navigation.update(cx, |navigation, cx| navigation.open_session_at(session, opening, cx));
}

/// Whether nothing at all went on that the filter lets through.
fn is_empty(efficiency: &Efficiency) -> bool {
    let is_quiet = efficiency
        .buckets
        .iter()
        .all(|bucket| bucket.tokens.total() == 0 && bucket.succeeded_tool_calls == 0 && bucket.failed_tool_calls == 0);
    is_quiet && efficiency.compactions.total == 0 && Totals::of(efficiency, None).findings == 0
}

impl Render for EfficiencyPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (is_dimmed, trouble): (bool, Option<Trouble>) = match self.panel.read(cx).content(cx) {
            Content::Value { is_dimmed, trouble, .. } => (is_dimmed, trouble.cloned()),
            Content::Nothing { .. } | Content::Failed(_) => {
                let (panel, data) = (self.panel.clone(), self.data.clone());
                return panel_view(&panel, &data, window, cx, |_, _, _, _| div());
            }
        };
        self.follow_list(window, cx);
        let trouble = trouble.map(|trouble| {
            div()
                .flex_none()
                .px(size::PAGE_PADDING)
                .child(trouble_line(&trouble, &self.panel, cx))
        });
        let nothing = self.shown.as_ref().filter(|shown| is_empty(&shown.value)).map(|shown| {
            let has_history = shown.value.period.is_some();
            let filter = &shown.question.filter;
            nothing_passes(&self.data, filter, Lacking::SessionsAndWork, has_history, cx)
        });
        let page = cx.entity();
        let content = nothing.unwrap_or_else(|| {
            // Only the layout knows the width that the page gets.
            container_query(move |room, window, cx| page.update(cx, |page, cx| page.content(room.width, window, cx)))
                .into_any_element()
        });
        div()
            .id(("panel", self.panel.entity_id()))
            .flex()
            .flex_col()
            .size_full()
            .children(trouble)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(is_dimmed, |content| content.opacity(DIMMED))
                    .child(content),
            )
            .into_any_element()
    }
}
