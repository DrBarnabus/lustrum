mod detail;
mod table;
#[cfg(test)]
mod tests;
mod words;

use std::{collections::HashMap, rc::Rc};

use gpui_kit::{
    AnyElement, AppContext, Context, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Pixels, Render, ScrollHandle, Styled, Subscription, Window, div, point, prelude::FluentBuilder, px,
};
use lustrum_model::{
    CallList, DescriptorChoice, DescriptorOrder, Dimension, Filter, Report, ReportRequest, Tool, ToolKind, ToolReport,
    ToolRequest,
};

use crate::{
    data::{Content, Data, Panel, Place},
    filter_bar::{Lacking, nothing_passes},
    navigation::{ChosenTool, Page, ToolsOpening, ToolsOrder, ToolsView},
    panel_view::{DIMMED, panel_view, trouble_line},
    tool_rows,
    ui::{
        ActiveColours, Fixed, KeptPlace, ListRows, Pane, Roving, Row, RowBounds, Table, TextStyles, Tone, TwoPanes,
        size,
    },
};
use detail::{Shown, Trend};

const WIDTH_OF_TABLE: Pixels = px(596.);
/// How many tools are listed above the chosen one before all are wanted.
const FIRST_TOOLS: usize = 9;
const EDGE: Pixels = px(6.);
const GAP_BETWEEN_PARTS: Pixels = px(18.);
const NOTE_HEIGHT: Pixels = px(34.);
const SHOW_ALL: &str = "show-all";
const SHOW_FEWER: &str = "show-fewer";

impl ChosenTool {
    fn whole(tool: impl Into<String>) -> Self {
        Self {
            tool: tool.into(),
            descriptor: DescriptorChoice::Any,
        }
    }
}

/// What is left to do of an opening until there is an answer to the present filter.
struct Arrival {
    chooses_first: bool,
    /// The answer that there was already, if there is newer data.
    outdated: Option<Rc<Report>>,
}

/// What a list on this page is of.
#[derive(PartialEq)]
enum ListOf {
    Tools {
        question: Rc<ReportRequest>,
        order: ToolsOrder,
        is_whole: bool,
        chosen: Option<String>,
    },
    Descriptors {
        question: Rc<ToolRequest>,
        is_whole: bool,
        chosen: DescriptorChoice,
    },
    Calls(Rc<ToolRequest>),
}

pub struct ToolsPage {
    data: Data,
    report: Entity<Panel<ReportRequest>>,
    order: ToolsOrder,
    /// Only matters while the table is above the chosen tool.
    has_all_tools: bool,
    /// Every tool that a report had, for one that the present report leaves out.
    known: HashMap<String, Tool>,

    /// `None` until something was called or asked for.
    chosen: Option<ChosenTool>,
    arrival: Option<Arrival>,
    detail: Option<Asking>,
    descriptors_by: DescriptorOrder,
    all_descriptors_of: Option<String>,
    call_list: CallList,
    trend: Trend,
    shown: Option<Shown>,

    scroll: ScrollHandle,
    panes: TwoPanes,
    /// Rows to scroll to as soon as they are there.
    revealed_tool: Option<ElementId>,
    revealed_descriptor: Option<ElementId>,
    is_top_wanted: bool,
    /// The chosen tool gets the focus as soon as it is there, if this still has it by then.
    focus_comes_from: Option<FocusHandle>,
    /// Those of the pane beside the chosen tool, or none while everything is below each other.
    place_in_table: KeptPlace<ListOf>,
    place_in_detail: KeptPlace<ListOf>,
    table_above: Option<ListRows<ListOf>>,
    tool_bounds: RowBounds,
    descriptor_bounds: RowBounds,
    call_bounds: RowBounds,
    tool_stops: Entity<Roving>,
    descriptor_stops: Entity<Roving>,
    call_stops: Entity<Roving>,
    name_focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

struct Asking {
    panel: Entity<Panel<ToolRequest>>,
    _subscription: Subscription,
}

impl ToolsPage {
    pub fn new(data: Data, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        let by_tool = |filter: &Filter| ReportRequest {
            filter: filter.clone(),
            by: Dimension::Tool,
        };
        let report = data.panel(Place::Page(Page::Tools), by_tool, cx);
        let subscriptions = [
            cx.observe(&report, |page, _, cx| {
                page.follow_report(cx);
                cx.notify();
            }),
            cx.subscribe(&data.navigation, |page, _, view: &ToolsView, cx| page.restore(view, cx)),
            cx.observe(&data.navigation, |page, navigation, cx| {
                let navigation = navigation.read(cx);
                // Whoever has gone elsewhere in the meantime no longer waits for the tool.
                if navigation.page() != Page::Tools || navigation.session().is_some() {
                    page.focus_comes_from = None;
                }
            }),
        ];
        Self {
            data,
            report,
            order: ToolsOrder::MOST_CALLS_FIRST,
            has_all_tools: false,
            known: HashMap::new(),
            chosen: None,
            arrival: None,
            detail: None,
            descriptors_by: DescriptorOrder::TotalTime,
            all_descriptors_of: None,
            call_list: CallList::Slowest,
            trend: Trend::Calls,
            shown: None,
            panes: TwoPanes::new(&scroll, Fixed::First(WIDTH_OF_TABLE)),
            scroll,
            revealed_tool: None,
            revealed_descriptor: None,
            is_top_wanted: false,
            focus_comes_from: None,
            place_in_table: KeptPlace::default(),
            place_in_detail: KeptPlace::default(),
            table_above: None,
            tool_bounds: RowBounds::default(),
            descriptor_bounds: RowBounds::default(),
            call_bounds: RowBounds::default(),
            tool_stops: cx.new(|_| Roving::default()),
            descriptor_stops: cx.new(|_| Roving::default()),
            call_stops: cx.new(|_| Roving::default()),
            name_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    /// `page_focus` has the focus until the chosen tool gets it.
    pub(crate) fn begin_with(&mut self, opening: &ToolsOpening, page_focus: &FocusHandle, cx: &mut Context<Self>) {
        let ToolsView { order, chosen } = opening.view(self.order);
        self.order = order;
        self.arrival = None;
        let tool = match opening {
            ToolsOpening::Tool(tool) | ToolsOpening::Descriptor { tool, .. } => Some(tool),
            ToolsOpening::SortedBy { .. } => {
                self.scroll.set_offset(point(px(0.), px(0.)));
                None
            }
        };
        self.has_all_tools = false;
        self.all_descriptors_of = None;
        self.revealed_tool = tool.map(|tool| tool_rows::id(&tool.name));
        self.focus_comes_from = Some(page_focus.clone());
        if let Some((tool, chosen)) = tool.zip(chosen) {
            self.known.entry(tool.name.clone()).or_insert_with(|| tool.clone());
            self.is_top_wanted = true;
            self.set_chosen(chosen, cx);
        }
        self.await_report(tool.is_none(), cx);
    }

    /// Back to what a step had, which leaves the focus alone.
    fn restore(&mut self, view: &ToolsView, cx: &mut Context<Self>) {
        self.order = view.order;
        self.has_all_tools = false;
        self.all_descriptors_of = None;
        match &view.chosen {
            Some(chosen) => {
                self.choose(chosen.clone(), cx);
                self.revealed_tool = Some(tool_rows::id(&chosen.tool));
            }
            None => {
                self.revealed_tool = None;
                self.focus_comes_from = None;
                self.await_report(true, cx);
            }
        }
    }

    fn await_report(&mut self, chooses_first: bool, cx: &mut Context<Self>) {
        if let (true, Some(Asking { panel, .. })) = (chooses_first, &self.detail) {
            panel.update(cx, Panel::hold);
        }
        // The filter can have changed with the opening, which the panel hears of only after it.
        self.report.update(cx, Panel::look);
        let report = self.report.read(cx);
        let outdated = match report.content(cx) {
            Content::Value { value, .. } if report.needs_answer() => Some(value.clone()),
            _ => None,
        };
        self.arrival = Some(Arrival {
            chooses_first,
            outdated,
        });
        self.arrive(cx);
        cx.notify();
    }

    fn arrive(&mut self, cx: &mut Context<Self>) {
        let Some(arrival) = &self.arrival else { return };
        let Content::Value {
            question,
            value,
            trouble,
            ..
        } = self.report.read(cx).content(cx)
        else {
            return;
        };
        let is_outdated = self.report.read(cx).needs_answer()
            && arrival
                .outdated
                .as_ref()
                .is_some_and(|outdated| Rc::ptr_eq(outdated, value));
        let is_of_filter = self.data.filter.read(cx).filter() == Some(&question.filter);
        let Report::Tools(report) = &**value else { return };
        if !is_of_filter || (is_outdated && trouble.is_none()) {
            return;
        }
        let chooses_first = arrival.chooses_first;
        let mut tools: Vec<_> = report.rows.iter().collect();
        self.order.sort(&mut tools);
        let first = tools.first().map(|row| ChosenTool::whole(&row.tool.name));
        if first.is_none() {
            self.revealed_tool = None;
            self.focus_comes_from = None;
        }
        self.arrival = (chooses_first && first.is_none()).then_some(Arrival {
            chooses_first,
            outdated: None,
        });
        if let Some(first) = first.filter(|_| chooses_first) {
            self.set_chosen(first, cx);
        }
    }

    /// Takes the place of what an opening would have chosen.
    fn choose(&mut self, chosen: ChosenTool, cx: &mut Context<Self>) {
        self.arrival = None;
        self.revealed_tool = None;
        self.focus_comes_from = None;
        self.set_chosen(chosen, cx);
    }

    fn set_chosen(&mut self, chosen: ChosenTool, cx: &mut Context<Self>) {
        cx.notify();
        if self.chosen.as_ref().is_none_or(|before| before.tool != chosen.tool) {
            self.is_top_wanted = true;
            let row = tool_rows::id(&chosen.tool);
            self.tool_stops.update(cx, |stops, _| stops.set_current(row));
        }
        self.chosen = Some(chosen);
        self.tell_view(self.chosen.clone(), cx);
        self.ask(cx);
    }

    fn tell_view(&self, chosen: Option<ChosenTool>, cx: &mut Context<Self>) {
        let order = self.order;
        self.data.navigation.update(cx, |navigation, _| {
            navigation.set_tools_view(ToolsView { order, chosen })
        });
    }

    /// Back to all calls of the tool. Says whether only a part of them was chosen.
    pub(crate) fn let_go(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(chosen) = &self.chosen else { return false };
        if self.awaits_first() || chosen.descriptor == DescriptorChoice::Any {
            return false;
        }
        self.choose(ChosenTool::whole(chosen.tool.clone()), cx);
        true
    }

    /// Whether the chosen tool is only the one from before.
    fn awaits_first(&self) -> bool {
        self.arrival.as_ref().is_some_and(|arrival| arrival.chooses_first)
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        if self.awaits_first() {
            return;
        }
        let Some(ChosenTool { tool, descriptor }) = self.chosen.clone() else {
            return;
        };
        let (descriptors_by, calls) = (self.descriptors_by, self.call_list);
        let question = move |filter: &Filter| ToolRequest {
            filter: filter.clone(),
            name: tool.clone(),
            descriptor: descriptor.clone(),
            descriptors_by,
            calls,
        };
        if let Some(Asking { panel, .. }) = &self.detail {
            panel.update(cx, |panel, cx| panel.change_question(question, cx));
            return;
        }
        let panel = self.data.panel(Place::Page(Page::Tools), question, cx);
        self.detail = Some(Asking {
            _subscription: cx.observe(&panel, |page, _, cx| {
                page.follow_detail(cx);
                cx.notify();
            }),
            panel,
        });
    }

    fn report<'a>(&'a self, cx: &'a Context<Self>) -> Option<&'a ToolReport> {
        match self.report.read(cx).content(cx) {
            Content::Value { value, .. } => match &**value {
                Report::Tools(report) => Some(report),
                Report::Usage(_) => None,
            },
            Content::Nothing { .. } | Content::Failed(_) => None,
        }
    }

    fn follow_report(&mut self, cx: &mut Context<Self>) {
        let Some(report) = self.report(cx) else { return };
        // The service answers with the most called first.
        let most_called = report.rows.first().map(|row| ChosenTool::whole(&row.tool.name));
        let tools: Vec<_> = report.rows.iter().map(|row| row.tool.clone()).collect();
        self.known
            .extend(tools.into_iter().map(|tool| (tool.name.clone(), tool)));
        self.arrive(cx);
        if let Some(most_called) = most_called.filter(|_| self.chosen.is_none() && self.arrival.is_none()) {
            self.set_chosen(most_called, cx);
        }
        // What the tool is can be news.
        self.follow_detail(cx);
    }

    /// Of one that no report had, only the name is known.
    fn tool(&self, name: &str) -> Tool {
        self.known.get(name).cloned().unwrap_or_else(|| Tool {
            name: name.to_owned(),
            kind: ToolKind::Other,
            mcp_server: None,
        })
    }

    fn tool_table(
        &mut self,
        (question, report): (&Rc<ReportRequest>, &ToolReport),
        is_dimmed: bool,
        pane: &Pane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let columns = table::COLUMNS.map(|column| {
            let direction = (self.order.by == column).then_some(self.order.direction);
            table::column(column).sortable(
                direction,
                cx.listener(move |page, _, _, cx| {
                    page.order = page.order.after_click(column);
                    page.tell_view(page.chosen.clone().filter(|_| !page.awaits_first()), cx);
                    cx.notify();
                }),
            )
        });
        let mut tools: Vec<_> = report.rows.iter().collect();
        self.order.sort(&mut tools);
        let chosen = self.chosen.as_ref().map(|chosen| chosen.tool.as_str());
        let place = tools.iter().position(|row| Some(row.tool.name.as_str()) == chosen);
        let is_whole = pane.is_beside || self.has_all_tools;
        let folded = table::first_rows(tools.len(), FIRST_TOOLS, place);
        let is_cut = folded.len() < tools.len();
        let places = if is_whole { (0..tools.len()).collect() } else { folded };
        let first_hidden = (0..tools.len()).find(|place| !places.contains(place));
        let first_hidden = first_hidden.and_then(|place| tools.get(place));
        let first_hidden = first_hidden.map(|row| tool_rows::id(&row.tool.name));
        let rows = places.iter().filter_map(|place| tools.get(*place)).map(|row| {
            let name = row.tool.name.clone();
            table::row(row)
                .selected(chosen == Some(name.as_str()))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.choose(ChosenTool::whole(&name), cx);
                    if std::mem::take(&mut page.has_all_tools) {
                        page.revealed_tool = Some(tool_rows::id(&name));
                    }
                }))
        });
        let mut rows: Vec<_> = rows.collect();
        rows.extend(first_hidden.map(|next| {
            show_all(tools.len() as u64, tools.len()).on_click(cx.listener(move |page, _, window, cx| {
                page.has_all_tools = true;
                page.tool_stops
                    .update(cx, |stops, cx| stops.focus(next.clone(), window, cx));
                cx.notify();
            }))
        }));
        if is_cut && self.has_all_tools && !pane.is_beside {
            rows.push(show_fewer().on_click(cx.listener(|page, _, window, cx| {
                page.has_all_tools = false;
                page.revealed_tool = Some(SHOW_ALL.into());
                page.tool_stops
                    .update(cx, |stops, cx| stops.focus(SHOW_ALL.into(), window, cx));
                cx.notify();
            })));
        }
        let list = ListRows {
            of: ListOf::Tools {
                question: question.clone(),
                order: self.order,
                is_whole,
                chosen: chosen.map(str::to_owned),
            },
            controls: rows.len() - places.len(),
            rows: rows.iter().take(places.len()).map(|row| row.id().clone()).collect(),
            bounds: self.tool_bounds.clone(),
            stops: self.tool_stops.clone(),
        };
        let is_settled = self.arrival.is_none();
        let revealed = self
            .revealed_tool
            .take_if(|row| is_settled || rows.iter().any(|listed| listed.id() == row));
        let is_choice_there = place.is_some() && self.arrival.as_ref().is_none_or(|arrival| !arrival.chooses_first);
        let page_focus = self.focus_comes_from.take_if(|_| is_settled || is_choice_there);
        let row_to_focus = chosen.filter(|_| is_choice_there).map(tool_rows::id);
        if let Some((_, row)) = page_focus.filter(|focus| focus.is_focused(window)).zip(row_to_focus) {
            self.tool_stops.update(cx, |stops, cx| stops.focus(row, window, cx));
        }
        if pane.is_beside {
            self.place_in_table
                .follow(vec![list], size::TABLE_ROW_HEIGHT, &pane.scroll, window, cx);
        } else {
            self.place_in_table.forget();
            self.table_above = Some(list);
        }
        let table = Table::new("by-tool", "Tools", columns, &pane.scroll)
            .edge(EDGE)
            .stops(&self.tool_stops)
            .measured_by(&self.tool_bounds)
            .reveal(revealed)
            .rows(rows);
        let colours = cx.colours();
        let note = div()
            .flex()
            .flex_none()
            .items_center()
            .h(NOTE_HEIGHT)
            .label()
            .text_color(colours.quiet_text)
            .child("* Can include waiting for permission or for earlier calls, unless a call was timed exactly");
        div()
            .flex()
            .flex_col()
            .px(size::PAGE_PADDING)
            .pt(GAP_BETWEEN_PARTS)
            .when(pane.is_beside, |part| part.min_h_full())
            .when(is_dimmed, |part| part.opacity(DIMMED))
            .child(table)
            .when(pane.is_beside, |part| part.child(div().flex_1()))
            .child(if pane.is_beside {
                note.border_t_1().border_color(colours.hairline)
            } else {
                note
            })
    }
}

/// Only `listed` of them can be shown.
fn show_all(total: u64, listed: usize) -> Row {
    let total_in_words = lustrum_format::exact_count(total);
    let words = if total > listed as u64 {
        format!("Show the first {listed} of {total_in_words}")
    } else {
        format!("Show all {total_in_words}")
    };
    Row::new(SHOW_ALL, [(words, Tone::Quiet)])
}

fn show_fewer() -> Row {
    Row::new(SHOW_FEWER, [("Show fewer", Tone::Quiet)])
}

impl Render for ToolsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = match self.report.read(cx).content(cx) {
            Content::Value {
                question,
                value,
                is_dimmed,
                trouble,
                ..
            } => Some((question.clone(), value.clone(), is_dimmed, trouble.cloned())),
            Content::Nothing { .. } | Content::Failed(_) => None,
        };
        let Some((question, report, is_dimmed, trouble)) = shown else {
            return panel_view(&self.report, &self.data, window, cx, |_, _, _, _| div());
        };
        let (has_trouble, page) = (trouble.is_some(), cx.entity());
        let trouble = trouble.map(|trouble| {
            div()
                .flex_none()
                .px(size::PAGE_PADDING)
                .child(trouble_line(&trouble, &self.report, cx))
        });
        let content: AnyElement = match &*report {
            Report::Tools(tools) if tools.rows.is_empty() => {
                let has_history = tools.period.is_some();
                let nothing = nothing_passes(&self.data, &question.filter, Lacking::ToolCalls, has_history, cx);
                div()
                    .size_full()
                    .when(is_dimmed, |part| part.opacity(DIMMED))
                    .child(nothing)
                    .into_any_element()
            }
            Report::Tools(_) => {
                let (of_table, of_detail, report) = (page.clone(), page, Rc::clone(&report));
                let panes = self.panes.show(
                    move |pane, window, cx| {
                        of_table.update(cx, |page, cx| match &*report {
                            Report::Tools(report) => page
                                .tool_table((&question, report), is_dimmed, pane, window, cx)
                                .into_any_element(),
                            Report::Usage(_) => div().into_any_element(),
                        })
                    },
                    move |pane, window, cx| {
                        of_detail.update(cx, |page, cx| page.chosen_tool(has_trouble, pane, window, cx))
                    },
                );
                panes.into_any_element()
            }
            Report::Usage(_) => div().into_any_element(),
        };
        div()
            .id(("panel", self.report.entity_id()))
            .flex()
            .flex_col()
            .size_full()
            .children(trouble)
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }
}
