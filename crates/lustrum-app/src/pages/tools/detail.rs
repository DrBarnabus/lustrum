//! The chosen tool: its totals, its trend, what it was called with, and its calls.

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, AppContext, Context, ElementId, Entity, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement, Styled, StyledText, Subscription,
    TestSupportExt, Window, div, point, prelude::FluentBuilder, px,
};
use jiff::tz::TimeZone;
use lustrum_format::{counted, duration, exact_count, exact_duration, exact_size, one_line, size};
use lustrum_model::{
    CallList, DescriptorChoice, Direction, ListedCall, NamedSession, Outcome, ThreadId, Tool, ToolDetail, ToolRequest,
    ToolTotals,
};

use super::{
    Asking, EDGE, GAP_BETWEEN_PARTS, ListOf, SHOW_ALL, ToolsPage, show_all, show_fewer,
    table::{self, ORDERS_OF_DESCRIPTORS, first_rows},
    words::{Descriptor, kind, subject},
};
use crate::{
    charts::{
        Calls, CallsOverTime, Chart, Clicked, Figure, LineOverTime, TimeFrame, TimedCalls, UnknownTimeZone,
        failed_legend,
    },
    data::{Content, Panel},
    filter_bar::{Lacking, nothing_passes},
    navigation::{ChosenTool, Opening},
    panel_view::{DIMMED, panel_view, trouble_line},
    timeline::{Selection, clock, type_name},
    tool_rows::{self, MAY_INCLUDE_WAITING},
    ui::{
        ActiveColours, Column, FocusRingInside, HoverText, Icon, ListRows, Pane, Row, ScrollIntoView, Switch, Table,
        TextStyles, Tone, size as sizes,
    },
    wording::UNTITLED,
};

const FIRST_DESCRIPTORS: usize = 8;
const HEAD_HEIGHT: Pixels = px(28.);
/// So that they stand on the same line as the larger name before them.
const TOTALS_ABOVE_FOOT: Pixels = px(2.5);
const SERVER_ABOVE_FOOT: Pixels = px(3.);
const MESSAGE_HEIGHT: Pixels = px(240.);
const NONE_FINISHED: &str = "No call ran and finished";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trend {
    Calls,
    P95,
}

/// The latest answer about a tool, whichever is chosen by now.
pub struct Shown {
    question: Rc<ToolRequest>,
    value: Rc<ToolDetail>,
    tool: Tool,
    /// `None` if nobody knows the time zone of the filter here.
    charts: Option<Charts>,
}

struct Charts {
    calls: Entity<Chart<CallsOverTime>>,
    p95: Entity<Chart<LineOverTime>>,
    _subscriptions: [Subscription; 2],
}

/// How dates are written, which only have a year if it isn't the present one.
struct Calendar {
    zone: TimeZone,
    this_year: Option<i16>,
}

impl Calendar {
    fn short(&self, call: &ListedCall) -> String {
        let is_this_year = clock(call.started_at, &self.zone, "%Y").parse().ok() == self.this_year;
        let pattern = if is_this_year { "%-d %b, %H:%M" } else { "%-d %b %Y" };
        clock(call.started_at, &self.zone, pattern)
    }

    fn whole(&self, call: &ListedCall) -> String {
        clock(call.started_at, &self.zone, "%a %-d %b %Y, %H:%M:%S")
    }
}

impl ToolsPage {
    pub fn follow_detail(&mut self, cx: &mut Context<Self>) {
        let Some(Asking { panel, .. }) = &self.detail else {
            return;
        };
        let Content::Value { question, value, .. } = panel.read(cx).content(cx) else {
            return;
        };
        let tool = self.tool(&question.name);
        let is_shown = |shown: &Shown| Rc::ptr_eq(&shown.value, value) && shown.tool == tool;
        if self.shown.as_ref().is_some_and(is_shown) {
            return;
        }
        let (question, value) = (question.clone(), value.clone());
        let charts = self.shown.take().and_then(|shown| shown.charts);
        let charts = self
            .charts(charts, &question, &value, &tool, cx)
            .inspect_err(|error| tracing::error!("could not draw the charts: {error}"));
        self.shown = Some(Shown {
            question,
            value,
            tool,
            charts: charts.ok(),
        });
    }

    fn charts(
        &self,
        charts: Option<Charts>,
        question: &ToolRequest,
        detail: &ToolDetail,
        tool: &Tool,
        cx: &mut Context<Self>,
    ) -> Result<Charts, UnknownTimeZone> {
        let frame = TimeFrame {
            filter: question.filter.clone(),
            period: detail.period,
            bucket_size: detail.over_time.bucket_size,
            now: self.data.now(),
        };
        let name = subject(tool, &question.descriptor);
        let buckets = detail.over_time.buckets.iter();
        let calls = buckets.clone().map(|bucket| {
            let ToolTotals { calls, failed, .. } = bucket.totals;
            (bucket.starts_at, Calls { all: calls, failed })
        });
        let calls = CallsOverTime::new(&name, &frame, calls)?;
        let p95 = buckets.map(|bucket| {
            let totals = &bucket.totals;
            let timed = TimedCalls {
                calls: totals.succeeded + totals.failed,
                exactly_timed: totals.time.map_or(0, |time| time.exactly_timed_calls),
                p95_ms: totals.time.map(|time| time.p95_ms),
            };
            (bucket.starts_at, timed)
        });
        let p95 = LineOverTime::p95(&name, &frame, p95)?;
        if let Some(charts) = charts {
            charts.calls.update(cx, |chart, cx| chart.set_figure(calls, cx));
            charts.p95.update(cx, |chart, cx| chart.set_figure(p95, cx));
            return Ok(charts);
        }
        let calls = cx.new(|cx| Chart::new(calls, cx));
        let p95 = cx.new(|cx| Chart::new(p95, cx));
        Ok(Charts {
            _subscriptions: [
                cx.subscribe(&calls, |page, _, clicked, cx| page.narrow(clicked, cx)),
                cx.subscribe(&p95, |page, _, clicked, cx| page.narrow(clicked, cx)),
            ],
            calls,
            p95,
        })
    }

    fn narrow(&self, Clicked(slice): &Clicked, cx: &mut Context<Self>) {
        self.data
            .navigation
            .update(cx, |navigation, cx| navigation.narrow(slice, cx));
    }

    /// `has_trouble` is whether the page says already why there is nothing newer.
    pub fn chosen_tool(
        &mut self,
        has_trouble: bool,
        pane: &Pane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut lists: Vec<_> = self.table_above.take().into_iter().collect();
        let Some(Asking { panel, .. }) = &self.detail else {
            return div().into_any_element();
        };
        let panel = panel.clone();
        if std::mem::take(&mut self.is_top_wanted) && pane.is_beside {
            pane.scroll.set_offset(point(px(0.), px(0.)));
        }
        let state = match panel.read(cx).content(cx) {
            Content::Value { is_dimmed, trouble, .. } => Some((is_dimmed, trouble.cloned())),
            Content::Nothing { .. } | Content::Failed(_) => None,
        };
        let (Some((is_dimmed, trouble)), Some(shown)) = (state, self.shown.take()) else {
            self.place_in_detail.forget();
            return nothing_yet(&panel, self, window, cx);
        };
        let trouble = trouble.filter(|_| !has_trouble);
        let trouble = trouble.map(|trouble| trouble_line(&trouble, &panel, cx));
        let revealed = self.revealed_descriptor.take();
        let parts = self.parts(&shown, revealed, pane, &mut lists, cx);
        self.shown = Some(shown);
        self.place_in_detail
            .follow(lists, sizes::TABLE_ROW_HEIGHT, &pane.scroll, window, cx);
        div()
            .flex()
            .flex_col()
            .gap(GAP_BETWEEN_PARTS)
            .px(sizes::PAGE_PADDING)
            .pt(if pane.is_beside { px(14.) } else { px(0.) })
            .pb(sizes::PAGE_PADDING)
            .children(trouble)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(GAP_BETWEEN_PARTS)
                    .when(is_dimmed, |parts| parts.opacity(DIMMED))
                    .children(parts),
            )
            .into_any_element()
    }

    /// Adds what it lists to `lists`, from the top.
    fn parts(
        &self,
        shown: &Shown,
        revealed: Option<ElementId>,
        pane: &Pane,
        lists: &mut Vec<ListRows<ListOf>>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut parts = vec![self.head(shown, cx).into_any_element()];
        let Shown {
            question, value, tool, ..
        } = shown;
        if value.totals.calls == 0 {
            let lacking = Lacking::CallsOf(subject(tool, &question.descriptor));
            let message = nothing_passes(&self.data, &question.filter, lacking, value.period.is_some(), cx);
            parts.push(div().h(MESSAGE_HEIGHT).child(message).into_any_element());
        } else if let Some(charts) = &shown.charts {
            parts.push(self.over_time(charts, &value.totals, cx).into_any_element());
        }
        let has_descriptors = value.descriptors.first.iter().any(|row| row.descriptor.is_some());
        if has_descriptors {
            let (list, element) = self.descriptors(shown, revealed, pane, cx);
            lists.push(list);
            parts.push(element.into_any_element());
        }
        if value.totals.calls > 0 {
            let (list, element) = self.calls(shown, has_descriptors, pane, cx);
            lists.push(list);
            parts.push(element.into_any_element());
        }
        parts
    }

    fn head(&self, shown: &Shown, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Shown {
            question, value, tool, ..
        } = shown;
        let colours = cx.colours();
        let (name, server) = tool_rows::name(tool);
        let is_whole = question.descriptor == DescriptorChoice::Any;
        // By now, another tool can be chosen.
        let whole = ChosenTool::whole(&question.name);
        let title = div()
            .id("tool-name")
            .test_support()
            // The same in both cases, so that the focus stays when the name has led back to the whole tool.
            .track_focus(&self.name_focus.clone().tab_stop(!is_whole))
            .min_w_0()
            .truncate()
            .when(server.is_some(), |title| {
                title.hover_text(one_line(&tool.name).into_owned())
            })
            .child(name.clone());
        let title = if is_whole {
            title.role(Role::Heading).aria_label(name.clone()).into_any_element()
        } else {
            title
                .role(Role::Button)
                .aria_label(format!("All calls of {name}"))
                .m(-sizes::FOCUS_RING_WIDTH)
                .rounded(px(4.))
                .text_color(colours.quiet_text)
                .cursor_pointer()
                .hover(|style| style.text_color(colours.text))
                .focus_ring_inside(cx)
                .on_click(cx.listener(move |page, _, _, cx| page.choose(whole.clone(), cx)))
                .scroll_into_view()
                .into_any_element()
        };
        let descriptor = match &question.descriptor {
            DescriptorChoice::Any => None,
            DescriptorChoice::Without => Some(None),
            DescriptorChoice::Only(descriptor) => Some(Some(descriptor.as_str())),
        };
        let descriptor = descriptor.map(|descriptor| {
            let short = Descriptor::of(tool, descriptor).name(&kind(tool));
            let whole = descriptor.map_or_else(|| short.clone(), |whole| one_line(whole).into_owned());
            div()
                .id("descriptor-name")
                .test_support()
                .role(Role::Heading)
                .aria_label(short.clone())
                .min_w_0()
                .truncate()
                .hover_text(whole)
                .child(short)
        });
        let chevron = Icon::Forward
            .with_size(px(12.))
            .flex_none()
            .text_color(colours.quiet_text);
        let names = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .max_w_full()
            .session_headline()
            .child(title)
            .when_some(descriptor, |names, descriptor| names.child(chevron).child(descriptor));
        let quiet = |id: &'static str, text: String| {
            div()
                .id(id)
                .test_support()
                .role(Role::Label)
                .aria_label(text.clone())
                .text_color(colours.quiet_text)
                .child(text)
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_x(px(10.))
                    .child(names)
                    .children(server.map(|server| {
                        quiet("server", server)
                            .label()
                            .pb(SERVER_ABOVE_FOOT)
                            .min_w_0()
                            .truncate()
                    }))
                    .child(
                        quiet("totals", totals_in_words(&value.totals))
                            .flex_none()
                            .pb(TOTALS_ABOVE_FOOT),
                    ),
            )
            .children(exact_times(&value.totals).map(|words| exact_times_line(words, cx)))
    }

    fn over_time(&self, charts: &Charts, totals: &ToolTotals, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = cx.entity();
        let choices = [(Trend::Calls, "Calls"), (Trend::P95, "p95 time")];
        let switch = Switch::new("trend-of", "What to show", self.trend, choices, move |trend, _, cx| {
            page.update(cx, |page, cx| {
                page.trend = trend;
                cx.notify();
            });
        });
        let has_legend = self.trend == Trend::Calls && totals.failed > 0;
        let unit = charts.calls.read(cx).figure().unit();
        section("Trend")
            .child(head_of_section(format!("Per {unit}"), switch).children(has_legend.then(|| failed_legend(cx))))
            .child(match self.trend {
                Trend::Calls => charts.calls.clone().into_any_element(),
                Trend::P95 if totals.time.is_none() => div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(LineOverTime::HEIGHT))
                    .child(note("no-times", NONE_FINISHED.to_owned(), cx))
                    .into_any_element(),
                Trend::P95 => charts.p95.clone().into_any_element(),
            })
    }

    fn descriptors(
        &self,
        shown: &Shown,
        revealed: Option<ElementId>,
        pane: &Pane,
        cx: &mut Context<Self>,
    ) -> (ListRows<ListOf>, impl IntoElement + use<>) {
        let Shown {
            question, value, tool, ..
        } = shown;
        let kind = kind(tool);
        let descriptors = &value.descriptors;
        let columns = ORDERS_OF_DESCRIPTORS.map(|(order, column)| {
            let direction = (question.descriptors_by == order).then_some(Direction::Descending);
            let sort = cx.listener(move |page, _, _, cx| {
                page.descriptors_by = order;
                page.ask(cx);
            });
            table::column(column).sortable(direction, sort)
        });
        let columns = [Column::text(kind.to_string())].into_iter().chain(columns);
        let chosen = match &self.chosen {
            Some(chosen) if chosen.tool == question.name => &chosen.descriptor,
            _ => &question.descriptor,
        };
        let is_chosen = |descriptor: Option<&str>| match chosen {
            DescriptorChoice::Any => false,
            DescriptorChoice::Without => descriptor.is_none(),
            DescriptorChoice::Only(chosen) => descriptor == Some(chosen),
        };
        let listed = &descriptors.first;
        let place = listed.iter().position(|row| is_chosen(row.descriptor.as_deref()));
        let is_open = self.all_descriptors_of.as_ref() == Some(&question.name);
        let folded = first_rows(listed.len(), FIRST_DESCRIPTORS, place);
        let is_foldable = folded.len() < listed.len();
        let places = if is_open { (0..listed.len()).collect() } else { folded };
        let rows = places.iter().filter_map(|place| listed.get(*place)).map(|row| {
            let descriptor = row.descriptor.as_deref();
            let named = Descriptor::of(tool, descriptor);
            let tone = if named.is_known() { Tone::Plain } else { Tone::Quiet };
            let folder = match &named {
                Descriptor::File { folder, .. } => folder.clone(),
                _ => None,
            };
            let numbers = ORDERS_OF_DESCRIPTORS.map(|(_, column)| table::cell(column, &row.totals));
            let cells = [(named.name(&kind), tone)].into_iter().chain(numbers);
            let choice = ChosenTool {
                tool: question.name.clone(),
                descriptor: match descriptor {
                    Some(descriptor) => DescriptorChoice::Only(descriptor.to_owned()),
                    None => DescriptorChoice::Without,
                },
            };
            let id = id_of_descriptor(descriptor);
            Row::new(id.clone(), cells)
                .beside_name(folder)
                .selected(is_chosen(descriptor))
                .details(tool_rows::details(&row.totals, None))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.choose(choice.clone(), cx);
                    if page.all_descriptors_of.take().is_some() {
                        page.revealed_descriptor = Some(id.clone());
                    }
                }))
        });
        let mut rows: Vec<_> = rows.collect();
        let first_hidden = (0..listed.len()).find(|place| !places.contains(place));
        let first_hidden = first_hidden.and_then(|place| listed.get(place));
        rows.extend(first_hidden.map(|row| {
            let (name, next) = (question.name.clone(), id_of_descriptor(row.descriptor.as_deref()));
            show_all(descriptors.total, listed.len()).on_click(cx.listener(move |page, _, window, cx| {
                page.all_descriptors_of = Some(name.clone());
                page.descriptor_stops
                    .update(cx, |stops, cx| stops.focus(next.clone(), window, cx));
                cx.notify();
            }))
        }));
        if is_open && is_foldable {
            rows.push(show_fewer().on_click(cx.listener(|page, _, window, cx| {
                page.all_descriptors_of = None;
                page.revealed_descriptor = Some(SHOW_ALL.into());
                page.descriptor_stops
                    .update(cx, |stops, cx| stops.focus(SHOW_ALL.into(), window, cx));
                cx.notify();
            })));
        }
        let is_all_shown = places.len() == listed.len();
        let is_cut = is_all_shown && descriptors.total > listed.len() as u64;
        let note = is_cut.then(|| {
            let (listed, total) = (listed.len(), exact_count(descriptors.total));
            let words = format!("The first {listed} of {total}. Narrow the dates or the filter for the rest.");
            note("more-descriptors", words, cx)
        });
        let list = ListRows {
            of: ListOf::Descriptors {
                question: question.clone(),
                is_whole: is_open,
                chosen: chosen.clone(),
            },
            controls: rows.len() - places.len(),
            rows: rows.iter().take(places.len()).map(|row| row.id().clone()).collect(),
            bounds: self.descriptor_bounds.clone(),
            stops: self.descriptor_stops.clone(),
        };
        let table = Table::new("descriptors", kind.to_string(), columns, &pane.scroll)
            .edge(EDGE)
            .stops(&self.descriptor_stops)
            .measured_by(&self.descriptor_bounds)
            .reveal(revealed)
            .rows(rows);
        (list, div().child(table).children(note))
    }

    fn calls(
        &self,
        shown: &Shown,
        has_descriptors: bool,
        pane: &Pane,
        cx: &mut Context<Self>,
    ) -> (ListRows<ListOf>, impl IntoElement + use<>) {
        let Shown {
            question, value, tool, ..
        } = shown;
        let list = question.calls;
        let page = cx.entity();
        let choices = [
            (CallList::Slowest, "Slowest"),
            (CallList::Failed, "Failed"),
            (CallList::Denied, "Denied"),
            (CallList::LargestResults, "Largest results"),
        ];
        let switch = Switch::new(
            "which-calls",
            "Which calls",
            self.call_list,
            choices,
            move |list, _, cx| {
                page.update(cx, |page, cx| {
                    page.call_list = list;
                    page.ask(cx);
                    cx.notify();
                });
            },
        );
        let calls = &value.calls;
        let (listed, total) = (calls.first.len() as u64, calls.total);
        let (count, spoken) = if total > listed {
            let (listed, total) = (exact_count(listed), counted(total, "call"));
            let count = format!("{listed} of {}", exact_count(calls.total));
            (count, format!("The first {listed} of {total}"))
        } else {
            (counted(total, "call"), counted(total, "call"))
        };
        let count = (total > 0).then(|| {
            div()
                .id("listed-calls")
                .test_support()
                .role(Role::Label)
                .aria_label(spoken)
                .flex_none()
                .label()
                .text_color(cx.colours().quiet_text)
                .child(count)
        });
        let of_whole_tool = has_descriptors && question.descriptor == DescriptorChoice::Any;
        let looks = Looks {
            list,
            kind: of_whole_tool.then(|| kind(tool).into_owned()),
            has_outcomes: list != CallList::Failed && calls.first.iter().any(|call| call.outcome == Outcome::Failed),
        };
        let filter = self.data.filter.read(cx);
        let calendar = Calendar {
            zone: filter.time_zone().cloned().unwrap_or(TimeZone::UTC),
            this_year: filter.today().map(|today| today.year()),
        };
        let rows = calls.first.iter().map(|call| {
            let (session, selection) = (
                call.session.clone(),
                Selection::Call {
                    thread: call.thread.clone(),
                    id: call.id.clone(),
                    started_at: call.started_at,
                },
            );
            looks
                .row(call, session_of(value, call), tool, &calendar)
                .on_click(cx.listener(move |page, _, _, cx| {
                    let (session, opening) = (session.clone(), Opening::At(selection.clone()));
                    page.data.navigation.update(cx, |navigation, cx| {
                        navigation.open_session_at(session, opening, cx);
                    });
                }))
        });
        let rows: Vec<_> = rows.collect();
        let none = calls.first.is_empty().then_some(match list {
            CallList::Slowest => NONE_FINISHED,
            CallList::Failed => "No call failed",
            CallList::Denied => "No call was denied",
            CallList::LargestResults => "No size of a result is known",
        });
        let finished = value.totals.succeeded + value.totals.failed;
        let without_size = finished.saturating_sub(total);
        let without_size =
            (list == CallList::LargestResults && total > 0 && without_size > 0).then(|| match without_size {
                1 => "The size of 1 more result isn't known".to_owned(),
                more => format!("The sizes of {} more results aren't known", exact_count(more)),
            });
        let notes = none.map(str::to_owned).into_iter().chain(without_size);
        let notes: Vec<_> = notes.map(|words| note("note-on-calls", words, cx)).collect();
        let listed = ListRows {
            of: ListOf::Calls(question.clone()),
            controls: 0,
            rows: rows.iter().map(|row| row.id().clone()).collect(),
            bounds: self.call_bounds.clone(),
            stops: self.call_stops.clone(),
        };
        let section = section("Calls")
            .child(head_of_section("Calls".to_owned(), switch).children(count))
            .child(
                Table::new("calls", "Calls", looks.columns(), &pane.scroll)
                    .without_heads()
                    .edge(EDGE)
                    .stops(&self.call_stops)
                    .measured_by(&self.call_bounds)
                    .rows(rows),
            )
            .children(notes);
        (listed, section)
    }
}

fn id_of_descriptor(descriptor: Option<&str>) -> ElementId {
    let id = match descriptor {
        Some(descriptor) => format!("descriptor {descriptor}"),
        None => "no descriptor".to_owned(),
    };
    SharedString::from(id).into()
}

fn nothing_yet(
    panel: &Entity<Panel<ToolRequest>>,
    page: &ToolsPage,
    window: &mut Window,
    cx: &mut Context<ToolsPage>,
) -> AnyElement {
    let view = panel_view(panel, &page.data, window, cx, |_, _, _, _| div());
    div().h(MESSAGE_HEIGHT).child(view).into_any_element()
}

/// What the list of calls has of each.
struct Looks {
    list: CallList,
    /// What the descriptors are, if they are shown.
    kind: Option<String>,
    has_outcomes: bool,
}

impl Looks {
    fn columns(&self) -> Vec<Column> {
        let mut columns = vec![Column::fixed("Started", px(100.))];
        columns.extend(self.kind.clone().map(|kind| Column::text(kind).parts(1.)));
        columns.push(Column::text("Session").parts(2.));
        if self.has_outcomes {
            columns.push(Column::fixed("Outcome", px(48.)));
        }
        columns.extend(match self.list {
            CallList::Slowest | CallList::Failed => Some(Column::number("Time", px(73.))),
            CallList::LargestResults => Some(Column::number("Result", px(73.))),
            CallList::Denied => None,
        });
        columns
    }

    fn row(&self, call: &ListedCall, session: Option<&NamedSession>, tool: &Tool, calendar: &Calendar) -> Row {
        let title = session.and_then(|session| session.title.as_deref());
        let title = title.map_or(UNTITLED.into(), one_line);
        let title_tone = if session.is_some_and(|session| session.title.is_some()) {
            Tone::Plain
        } else {
            Tone::Quiet
        };
        let descriptor = Descriptor::of(tool, call.descriptor.as_deref());
        let has_failed = call.outcome == Outcome::Failed;
        let tone = if has_failed { Tone::Failed } else { Tone::Plain };
        let mark = if call.has_exact_start { "" } else { "*" };
        let time = call.elapsed_ms.map(|time| format!("{}{mark}", duration(time)));

        let mut cells = vec![(calendar.short(call), Tone::Quiet)];
        if self.kind.is_some() {
            let tone = if descriptor.is_known() {
                Tone::Plain
            } else {
                Tone::Quiet
            };
            cells.push((descriptor.short_name(), tone));
        }
        cells.push((title.clone().into_owned(), title_tone));
        if self.has_outcomes {
            cells.push((if has_failed { "Failed" } else { "" }.to_owned(), Tone::Failed));
        }
        let or_none = |value: Option<String>| (value.unwrap_or_else(|| "-".to_owned()), tone);
        cells.extend(match self.list {
            CallList::Slowest | CallList::Failed => Some(or_none(time)),
            CallList::LargestResults => Some(or_none(call.result_bytes.map(size))),
            CallList::Denied => None,
        });

        let thread = thread_name(call, session);
        let mut details = vec![("Session", title.into_owned())];
        let project = session.and_then(|session| session.project.as_ref());
        details.extend(project.map(|project| ("Project", one_line(&project.display_name).into_owned())));
        details.push(("Thread", thread.clone()));
        if let Some(whole) = call.descriptor.as_deref().filter(|_| descriptor.is_known()) {
            details.push(("Called with", one_line(whole).into_owned()));
        }
        details.push(("Started", calendar.whole(call)));
        details.extend(call.elapsed_ms.map(|time| ("Time", exact_duration(time) + mark)));
        details.extend(call.result_bytes.map(|bytes| ("Result", exact_size(bytes))));
        details.push((
            "Outcome",
            match call.outcome {
                Outcome::Succeeded => "Succeeded",
                Outcome::Failed => "Failed",
                Outcome::Denied => "Denied",
            }
            .to_owned(),
        ));
        let is_marked = call.elapsed_ms.is_some() && !call.has_exact_start;
        if is_marked {
            details.push(("*", MAY_INCLUDE_WAITING.to_owned()));
        }
        // The same ID can be in two sessions, if one goes on from the other.
        let id = format!("call {:?} {:?} {}", call.session, call.thread, call.id);
        let mut row = Row::new(SharedString::from(id), cells).details(details).spoken(thread);
        if is_marked && matches!(self.list, CallList::Slowest | CallList::Failed) {
            row = row.spoken(format!("* {MAY_INCLUDE_WAITING}"));
        }
        row
    }
}

fn session_of<'a>(detail: &'a ToolDetail, call: &ListedCall) -> Option<&'a NamedSession> {
    let place = detail
        .sessions
        .binary_search_by(|named| named.session.cmp(&call.session));
    detail.sessions.get(place.ok()?)
}

fn thread_name(call: &ListedCall, session: Option<&NamedSession>) -> String {
    match &call.thread {
        ThreadId::Main => "Main thread".to_owned(),
        ThreadId::Subagent(id) => {
            let subagents = session.map(|session| session.subagents.as_slice()).unwrap_or_default();
            let subagent = subagents.iter().find(|subagent| subagent.id == *id);
            type_name(subagent.and_then(|subagent| subagent.subagent_type.as_deref())).into_owned()
        }
    }
}

/// Those that are neither listed as finished nor as denied are said as well, or the lists wouldn't add up.
fn totals_in_words(totals: &ToolTotals) -> String {
    let parts = [
        (totals.failed, "failed"),
        (totals.denied, "denied"),
        (totals.unfinished(), "not finished"),
    ];
    let parts = parts.into_iter().filter(|(calls, _)| *calls > 0);
    parts.fold(counted(totals.calls, "call"), |words, (calls, what)| {
        format!("{words}, {} {what}", exact_count(calls))
    })
}

/// The words, each with whether it is a number to stand out. `None` if there is nothing to be timed.
fn exact_times(totals: &ToolTotals) -> Option<Vec<(String, bool)>> {
    if totals.calls == 0 {
        return None;
    }
    let words = |text: &str| (text.to_owned(), false);
    let number = |time| (duration(time), true);
    let Some(time) = totals.time else {
        return Some(vec![words("No call ran and finished, so there are no times")]);
    };
    Some(
        match (time.exactly_timed_calls, time.exact_p50_ms.zip(time.exact_p95_ms)) {
            (0, _) | (_, None) => vec![words("No call was timed exactly")],
            (1, Some((took, _))) => vec![words("1 call was timed exactly: "), number(took)],
            (calls, Some((p50, p95))) => {
                let calls = exact_count(calls);
                vec![
                    words(&format!("Of {calls} calls that were timed exactly: p50 ")),
                    number(p50),
                    words(", p95 "),
                    number(p95),
                ]
            }
        },
    )
}

fn exact_times_line(words: Vec<(String, bool)>, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let mut line = String::new();
    let mut numbers = Vec::new();
    for (word, is_number) in words {
        let start = line.len();
        line.push_str(&word);
        if is_number {
            numbers.push((start..line.len(), HighlightStyle::color(colours.text)));
        }
    }
    div()
        .id("exact-times")
        .test_support()
        .role(Role::Label)
        .aria_label(line.clone())
        .label()
        .text_color(colours.quiet_text)
        .child(StyledText::new(line).with_highlights(numbers))
}

fn section(name: &'static str) -> impl ParentElement + IntoElement {
    div()
        .id(name)
        .test_support()
        .role(Role::Group)
        .aria_label(name)
        .flex_none()
}

fn head_of_section(title: String, switch: impl IntoElement) -> gpui_kit::Div {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(HEAD_HEIGHT)
        .mb(px(4.))
        .child(
            div()
                .id(SharedString::from(title.clone()))
                .test_support()
                .role(Role::Heading)
                .aria_label(title.clone())
                .flex_none()
                .strong()
                .child(title),
        )
        .child(switch)
        .child(div().flex_1())
}

fn note(id: &'static str, words: String, cx: &App) -> impl IntoElement + use<> {
    div()
        .id(id)
        .test_support()
        .role(Role::Label)
        .aria_label(words.clone())
        .py(px(3.))
        .text_color(cx.colours().quiet_text)
        .child(words)
}
