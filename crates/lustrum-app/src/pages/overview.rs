mod breakdowns;
mod headlines;
mod running;
#[cfg(test)]
mod tests;

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext, Axis, Context, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, StyleRefinement,
    Styled, Subscription, TestSupportExt, Window, container_query, div, prelude::FluentBuilder, px,
};
use lustrum_model::{Filter, Overview, OverviewRequest, SessionColumn, StackBy};

use crate::{
    charts::{
        ActivityByHour, Chart, Clicked, CostOverTime, Figure, SessionsAtOnce, UnknownTimeZone, cost_legend,
        heatmap_legend,
    },
    data::{AskOverview, Chosen, Content, Data, Panel, Place, Trouble},
    data_colours::ColourPlaces,
    filter_bar::{Lacking, nothing_passes},
    navigation::{Navigation, Page},
    panel_view::{DIMMED, panel_view, trouble_line},
    ui::{
        ActiveColours, FocusRingInside, HoverText, Icon, Roving, ScrollIntoView, Switch, TextStyles, cached,
        scroll_area, size,
    },
};
use breakdowns::{Breakdown, OnClick};
use headlines::{Change, Headline, Verdict, Way, headlines};
use running::RunningLine;

const COST_WIDTH: Pixels = px(440.);
/// Of the page without its padding. With less, the cost has a row of its own.
const LEAST_WIDTH_FOR_ONE_ROW: Pixels = px(1000.);
const LEAST_WIDTH_FOR_THREE_TABLES: Pixels = px(960.);
const GAP_BETWEEN_PARTS: Pixels = px(26.);
/// Of the chart of costs, if its legend has one line.
const TITLE_HEIGHT: Pixels = px(28.);
const EDGE: Pixels = px(6.);
const GAP_BETWEEN_NUMBERS: Pixels = px(2.);

pub(crate) use running::bind_keys;

pub struct OverviewPage {
    numbers: Entity<Numbers>,
    running: Entity<RunningLine>,
}

impl OverviewPage {
    pub fn new(data: Data, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        Self {
            numbers: cx.new(|cx| Numbers::new(data.clone(), scroll, cx)),
            running: cx.new(|cx| RunningLine::new(data, cx)),
        }
    }
}

impl Render for OverviewPage {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let style = StyleRefinement::default().w_full().flex_1().min_h_0();
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(cached(self.numbers.clone().into(), style, window))
            .child(self.running.clone())
    }
}

struct Numbers {
    data: Data,
    panel: Entity<Panel<AskOverview>>,
    stack_by: StackBy,
    colours: KeptColours,
    shown: Option<Shown>,
    scroll: ScrollHandle,
    _subscriptions: [Subscription; 2],
}

struct Shown {
    value: Rc<Overview>,
    headlines: [Headline; 5],
    breakdowns: [Breakdown; 3],
    /// `None` if nobody knows the time zone of the filter here.
    charts: Option<Charts>,
}

struct Charts {
    cost: Entity<Chart<CostOverTime>>,
    activity: Entity<Chart<ActivityByHour>>,
    sessions: Entity<Chart<SessionsAtOnce>>,
    _subscriptions: [Subscription; 3],
}

/// Whoever has a colour keeps it for as long as the same is chosen, whatever its dates are by now.
#[derive(Default)]
struct KeptColours {
    chosen: Option<Chosen>,
    places: ColourPlaces,
}

impl KeptColours {
    fn renew(&mut self, chosen: &Chosen, overview: &Overview) {
        let is_same = self.chosen.as_ref().is_some_and(|kept| kept.means_the_same_as(chosen));
        if !is_same {
            *self = Self {
                chosen: Some(chosen.clone()),
                places: ColourPlaces::default(),
            };
        }
        let rows = overview.by_model.iter().chain(&overview.by_project);
        self.places.renew(rows.map(|row| (row.group.clone(), row.usage.cost)));
    }
}

fn ask(stack_by: StackBy) -> impl Fn(&Filter) -> AskOverview {
    move |filter| AskOverview {
        filter: filter.clone(),
        stack_by,
    }
}

impl Numbers {
    fn new(data: Data, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        let stack_by = StackBy::Model;
        let panel = data.panel(Place::Page(Page::Overview), ask(stack_by), cx);
        let subscriptions = [
            cx.observe(&panel, |numbers, _, cx| {
                numbers.follow_answer(cx);
                cx.notify();
            }),
            cx.observe(&data.connection, |_, _, cx| cx.notify()),
        ];
        Self {
            data,
            panel,
            stack_by,
            colours: KeptColours::default(),
            shown: None,
            scroll,
            _subscriptions: subscriptions,
        }
    }

    fn stack_by(&mut self, stack_by: StackBy, cx: &mut Context<Self>) {
        self.stack_by = stack_by;
        self.panel
            .update(cx, |panel, cx| panel.change_question(ask(stack_by), cx));
        cx.notify();
    }

    fn follow_answer(&mut self, cx: &mut Context<Self>) {
        let Content::Value { question, value, .. } = self.panel.read(cx).content(cx) else {
            return;
        };
        if self.shown.as_ref().is_some_and(|shown| Rc::ptr_eq(&shown.value, value)) {
            return;
        }
        let (question, value) = (question.clone(), value.clone());
        let filter = self.data.filter.read(cx);
        let Some(zone) = filter.time_zone().cloned() else {
            return;
        };
        // Only the answer to what is chosen now ever arrives.
        self.colours.renew(filter.chosen(), &value);
        let headlines = headlines(&value, &zone);
        let breakdowns = Breakdown::all(&question, &value, &self.colours.places);
        let charts = self.shown.take().and_then(|shown| shown.charts);
        let charts = self.charts(charts, &question, &value, cx);
        self.shown = Some(Shown {
            value,
            headlines,
            breakdowns,
            charts: charts
                .inspect_err(|error| tracing::error!("could not draw the charts: {error}"))
                .ok(),
        });
    }

    fn charts(
        &self,
        charts: Option<Charts>,
        question: &AskOverview,
        overview: &Overview,
        cx: &mut Context<Self>,
    ) -> Result<Charts, UnknownTimeZone> {
        let request = OverviewRequest {
            filter: question.filter.clone(),
            stack_by: question.stack_by,
            now: self.data.now(),
        };
        let cost = CostOverTime::new(&request, overview, &self.colours.places)?;
        let activity = ActivityByHour::new(&request, overview);
        let sessions = SessionsAtOnce::new(&request, overview)?;
        if let Some(charts) = charts {
            charts.cost.update(cx, |chart, cx| chart.set_figure(cost, cx));
            charts.activity.update(cx, |chart, cx| chart.set_figure(activity, cx));
            charts.sessions.update(cx, |chart, cx| chart.set_figure(sessions, cx));
            return Ok(charts);
        }
        let cost = cx.new(|cx| Chart::new(cost, cx));
        let activity = cx.new(|cx| Chart::new(activity, cx));
        let sessions = cx.new(|cx| Chart::new(sessions, cx));
        Ok(Charts {
            _subscriptions: [
                cx.subscribe(&cost, |numbers, _, clicked, cx| numbers.follow(clicked, cx)),
                cx.subscribe(&activity, |numbers, _, clicked, cx| numbers.follow(clicked, cx)),
                cx.subscribe(&sessions, |numbers, _, clicked, cx| numbers.follow(clicked, cx)),
            ],
            cost,
            activity,
            sessions,
        })
    }

    /// To the sessions behind a part of a chart, which can still be that of an older filter. The one of now holds as well.
    fn follow(&self, Clicked(slice): &Clicked, cx: &mut Context<Self>) {
        if self.data.filter.update(cx, |filter, cx| filter.narrow(slice, cx)) {
            self.data
                .navigation
                .update(cx, |navigation, cx| navigation.open_page(Page::Sessions, cx));
        }
    }

    fn content(&mut self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let width = width - size::PAGE_PADDING * 2.;
        let page = div()
            .id("overview-scroll")
            .flex()
            .flex_col()
            .gap(GAP_BETWEEN_PARTS)
            .px(size::PAGE_PADDING)
            .pt(px(22.))
            .pb(size::PAGE_PADDING)
            .child(self.headline_numbers(&shown.headlines, width, window, cx))
            .children(shown.charts.as_ref().map(|charts| self.cost_over_time(charts, cx)))
            .child(self.tables(&shown.breakdowns, width, cx))
            .children(shown.charts.as_ref().map(|charts| activity(charts, width, cx)));
        scroll_area(&self.scroll, page).into_any_element()
    }

    fn headline_numbers(
        &self,
        headlines: &[Headline; 5],
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let stops: Vec<_> = headlines
            .iter()
            .map(|headline| ElementId::from(headline.label))
            .collect();
        let roving = Roving::of("headline-stops".into(), &stops, window, cx);
        let numbers: Vec<_> = headlines
            .iter()
            .zip(&stops)
            .map(|(headline, stop)| number(headline, roving.read(cx).stop(stop), &self.data.navigation, cx))
            .collect();
        let mut numbers = numbers.into_iter();
        let cost = numbers.next();
        let others = div()
            .flex()
            .flex_1()
            .min_w_0()
            .children(numbers.map(|number| div().flex_1().min_w_0().child(number)));
        let is_one_row = width >= LEAST_WIDTH_FOR_ONE_ROW;
        section("Headline numbers")
            .on_key_down(move |event, window, cx| {
                Roving::follow_key(&roving, &stops, Axis::Horizontal, event, window, cx);
            })
            .flex()
            .when(!is_one_row, |row| row.flex_col().gap(px(14.)))
            .child(
                div()
                    .flex_none()
                    .when(is_one_row, |cost| cost.w(COST_WIDTH))
                    .children(cost),
            )
            .child(others)
    }

    fn cost_over_time(&self, charts: &Charts, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = charts.cost.read(cx).figure().title();
        let numbers = cx.entity();
        let choices = [(StackBy::Model, "Model"), (StackBy::Project, "Project")];
        let switch = Switch::new(
            "stack-by",
            "Stack by",
            self.stack_by,
            choices,
            move |stack_by, _, cx| {
                numbers.update(cx, |numbers, cx| numbers.stack_by(stack_by, cx));
            },
        );
        // A legend of several lines takes its room from the chart, so that nothing below moves.
        section("Cost over time")
            .flex()
            .flex_col()
            .h(TITLE_HEIGHT + px(CostOverTime::HEIGHT))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_between()
                    .min_h(TITLE_HEIGHT)
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(TITLE_HEIGHT)
                            .gap(px(12.))
                            .child(heading(title))
                            .child(switch),
                    )
                    .child(div().flex_1().min_w_0().py(px(3.)).child(cost_legend(&charts.cost))),
            )
            .child(charts.cost.clone())
    }

    fn tables(&self, breakdowns: &[Breakdown; 3], width: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let columns = if width >= LEAST_WIDTH_FOR_THREE_TABLES { 3 } else { 2 };
        let filter = self.data.filter.clone();
        let narrow: OnClick = Rc::new(move |slice, cx| {
            filter.update(cx, |filter, cx| filter.narrow(slice, cx));
        });
        let tables = breakdowns
            .iter()
            .map(|breakdown| div().min_w_0().child(breakdown.table(&self.scroll, &narrow, cx)));
        let tables: Vec<_> = tables.collect();
        section("Breakdowns")
            .grid()
            .grid_cols(columns)
            .gap_x(size::COLUMN_GAP)
            .gap_y(GAP_BETWEEN_PARTS)
            .children(tables)
    }
}

fn activity(charts: &Charts, width: Pixels, cx: &App) -> impl IntoElement + use<> {
    let head = |title: String| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(26.))
            .gap(px(12.))
            .child(heading(title))
    };
    let activity = head(charts.activity.read(cx).figure().title()).child(heatmap_legend(&charts.activity, cx));
    let sessions = head(charts.sessions.read(cx).figure().title());
    let is_one_row = width >= LEAST_WIDTH_FOR_ONE_ROW;
    let column = |parts: f32| {
        div().min_w_0().when(is_one_row, |column| {
            column.flex_grow(parts).flex_shrink(1.).flex_basis(px(0.))
        })
    };
    section("Activity")
        .flex()
        .gap(size::COLUMN_GAP)
        .when(!is_one_row, |charts| charts.flex_col().gap(GAP_BETWEEN_PARTS))
        .child(column(612.).child(activity).child(charts.activity.clone()))
        .child(column(496.).child(sessions).child(charts.sessions.clone()))
}

fn section(
    name: &'static str,
) -> impl StatefulInteractiveElement + ParentElement + Styled + IntoElement + FluentBuilder {
    div()
        .id(name)
        .test_support()
        .role(Role::Group)
        .aria_label(name)
        .flex_none()
}

fn heading(text: String) -> impl IntoElement {
    div()
        .id(SharedString::from(text.clone()))
        .test_support()
        .role(Role::Heading)
        .aria_label(text.clone())
        .flex_none()
        .strong()
        .child(text)
}

/// Looks like text until the pointer or the focus is on it.
fn number(
    headline: &Headline,
    focus: Option<FocusHandle>,
    navigation: &Entity<Navigation>,
    cx: &App,
) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let (by, direction) = headline.order;
    let navigation = navigation.clone();
    let is_main = by == SessionColumn::Cost;
    let quiet = |text: String| div().label().text_color(colours.quiet_text).truncate().child(text);
    let value = div().truncate().child(headline.value.clone());
    let change = headline.change.as_ref().map(|change| changed(change, cx));
    let comparison = div()
        .flex()
        .gap(px(5.))
        .min_h(px(18.))
        .whitespace_nowrap()
        .children(change)
        .when(!headline.beside.is_empty(), |line| {
            line.child(div().min_w_0().truncate().child(headline.beside.clone()))
        });
    div()
        .id(headline.label)
        .test_support()
        .role(Role::Button)
        .aria_label(headline.spoken.clone())
        .ml(-EDGE)
        .mr(EDGE + GAP_BETWEEN_NUMBERS)
        .px(EDGE - size::FOCUS_RING_WIDTH)
        .my(-size::FOCUS_RING_WIDTH)
        .rounded(px(4.))
        .cursor_pointer()
        .focus_ring_inside(cx)
        .hover(|style| style.bg(colours.hover))
        .hover_details(headline.exact.now.clone(), headline.exact.before.clone())
        .child(quiet(headline.label.to_owned()))
        .child(if is_main {
            value.main_headline()
        } else {
            value.headline()
        })
        .child(comparison)
        .child(quiet(headline.below.clone()).min_h(px(16.)))
        .when_some(focus, |number, focus| number.track_focus(&focus))
        .on_click(move |_, _, cx| {
            navigation.update(cx, |navigation, cx| navigation.open_sessions_by(by, direction, cx));
        })
        .scroll_into_view()
}

fn changed(change: &Change, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let colour = match change.verdict {
        Verdict::Neutral => colours.quiet_text,
        Verdict::Better => colours.better,
        Verdict::Worse => colours.attention_icon,
    };
    let arrow = change.way.map(|way| match way {
        Way::Up => Icon::More,
        Way::Down => Icon::Less,
    });
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.))
        .strong()
        .children(arrow.map(|arrow| arrow.with_size(px(14.)).text_color(colour)))
        .child(change.words.clone())
}

fn is_empty(overview: &Overview) -> bool {
    let totals = &overview.totals;
    totals.sessions == 0 && totals.active_ms == 0 && totals.usage.tokens.total() == 0
}

impl Render for Numbers {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (is_dimmed, trouble, nothing): (bool, Option<Trouble>, _) = match self.panel.read(cx).content(cx) {
            Content::Value {
                question,
                value,
                is_dimmed,
                trouble,
                ..
            } => {
                let nothing = is_empty(value).then(|| {
                    let has_history = value.period.is_some();
                    nothing_passes(&self.data, &question.filter, Lacking::SessionsAndWork, has_history, cx)
                });
                (is_dimmed, trouble.cloned(), nothing)
            }
            Content::Nothing { .. } | Content::Failed(_) => {
                let (panel, data) = (self.panel.clone(), self.data.clone());
                return panel_view(&panel, &data, window, cx, |_, _, _, _| div());
            }
        };
        let trouble = trouble.map(|trouble| {
            div()
                .flex_none()
                .px(size::PAGE_PADDING)
                .child(trouble_line(&trouble, &self.panel, cx))
        });
        let numbers = cx.entity();
        let content = nothing.unwrap_or_else(|| {
            // Only the layout knows the width that the page gets.
            container_query(move |room, window, cx| {
                numbers.update(cx, |numbers, cx| numbers.content(room.width, window, cx))
            })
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
