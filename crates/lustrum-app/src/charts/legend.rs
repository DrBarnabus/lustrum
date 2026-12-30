use gpui_kit::{
    App, Div, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce, Role,
    SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, base::Button, div,
    prelude::FluentBuilder, px,
};

use super::{
    ActivityByHour, Chart, Clicked, CostOverTime, FirstMark, LEGEND_CONTEXT, LastMark, MarkAfter, MarkBefore,
    compactions::{FILLED, HOLLOW, WIDTH_OF_HOLLOW},
    cost::Entry,
};
use crate::ui::{
    ActiveColours, FocusRingInside, HoverText, TextStyles,
    drawing::{data_colour, square},
    size,
};

const WIDEST_ENTRY: Pixels = px(200.);
const ENTRY_PADDING: Pixels = px(5.);

/// To be put beside the title. The chart tells its subscribers of a click on an entry.
pub fn cost_legend(chart: &Entity<Chart<CostOverTime>>) -> impl IntoElement + use<> {
    CostLegend { chart: chart.clone() }
}

#[derive(IntoElement)]
struct CostLegend {
    chart: Entity<Chart<CostOverTime>>,
}

#[derive(Default)]
struct Stops {
    entries: Vec<FocusHandle>,
    current: usize,
}

impl RenderOnce for CostLegend {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let count = self.chart.read(cx).figure().legend().count();
        let stops = window.use_keyed_state("cost-legend-stops", cx, |_, _| Stops::default());
        stops.update(cx, |stops, cx| {
            while stops.entries.len() < count {
                stops.entries.push(cx.focus_handle());
            }
            let focused = stops.entries.iter().position(|entry| entry.is_focused(window));
            stops.current = focused.unwrap_or(stops.current).min(count.saturating_sub(1));
        });
        let go = |to: fn(usize, usize) -> usize| {
            let stops = stops.clone();
            move |window: &mut Window, cx: &mut App| {
                let next = to(stops.read(cx).current, count.saturating_sub(1));
                if let Some(entry) = stops.read(cx).entries.get(next).cloned() {
                    entry.focus(window, cx);
                }
            }
        };
        let [before, after, first, last] = [
            go(|current, _| current.saturating_sub(1)),
            go(|current, last| (current + 1).min(last)),
            go(|_, _| 0),
            go(|_, last| last),
        ];
        let Stops { entries, current } = stops.read(cx);
        let figure = self.chart.read(cx).figure();
        let buttons = figure.legend().zip(entries).map(|(entry, focus)| {
            let is_stop = entry.kind == *current;
            self.button(&entry, focus, is_stop, cx)
        });
        div()
            .id("cost-legend")
            .test_support()
            .role(Role::Group)
            .aria_label(if figure.is_by_model() { "Models" } else { "Projects" })
            .key_context(LEGEND_CONTEXT)
            .on_action(move |_: &MarkBefore, window, cx| before(window, cx))
            .on_action(move |_: &MarkAfter, window, cx| after(window, cx))
            .on_action(move |_: &FirstMark, window, cx| first(window, cx))
            .on_action(move |_: &LastMark, window, cx| last(window, cx))
            .flex()
            .flex_wrap()
            .justify_end()
            .min_w_0()
            .gap_x(px(4.))
            .mr(-ENTRY_PADDING)
            .children(buttons)
    }
}

impl CostLegend {
    fn button(&self, entry: &Entry, focus: &FocusHandle, is_stop: bool, cx: &App) -> impl IntoElement + use<> {
        let colours = cx.colours();
        let chart = self.chart.clone();
        let kind = entry.kind;
        let name: Div = div().min_w_0().truncate().child(entry.name.to_owned());
        let is_by_model = chart.read(cx).figure().is_by_model();
        let sentence = SharedString::from(format!("{}, {}", entry.name, entry.amount));
        Button::new(("kind", kind))
            .track_focus(focus)
            .tab_stop(is_stop)
            .accessibility_label(sentence.clone())
            .on_click(move |_, _, cx| {
                chart.update(cx, |chart, cx| cx.emit(Clicked(chart.figure().slice_of_kind(kind))));
            })
            .gap(px(5.))
            .max_w(WIDEST_ENTRY)
            .h(px(22.))
            .px(ENTRY_PADDING - size::FOCUS_RING_WIDTH)
            .rounded(px(4.))
            .label()
            .focus_ring_inside(cx)
            .hover(|style| style.bg(colours.hover))
            .child(square(data_colour(entry.colour, colours)))
            .child(if is_by_model { name.distinct_letters() } else { name })
            .hover_text(sentence)
    }
}

pub fn heatmap_legend(chart: &Entity<Chart<ActivityByHour>>, cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let most = chart.read(cx).figure().most();
    let shown = if most.is_some() { colours.heatmap.len() } else { 1 };
    let shades = colours.heatmap.iter().take(shown);
    let shades = shades.map(|shade| div().w(px(14.)).h(px(10.)).rounded(px(2.)).bg(*shade));
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(2.))
        .axis()
        .text_color(colours.quiet_text)
        .child(div().mr(px(4.)).child("None"))
        .children(shades)
        .when_some(most, |legend, most| {
            legend.child(div().ml(px(4.)).tabular_figures().child(most))
        })
}

pub fn failed_legend(cx: &App) -> impl IntoElement + use<> {
    entry(square(cx.colours().failure_mark), "Failed").text_color(cx.colours().text)
}

pub fn compactions_legend(cx: &App) -> impl IntoElement + use<> {
    let colours = cx.colours();
    let filled = div().flex_none().size(px(FILLED)).rounded_full().bg(colours.slate);
    let hollow = div()
        .flex_none()
        .size(px(HOLLOW))
        .rounded_full()
        .border(px(WIDTH_OF_HOLLOW))
        .border_color(colours.slate);
    div()
        .flex()
        .flex_none()
        .gap(px(10.))
        .text_color(colours.quiet_text)
        .child(entry(filled, "Main thread"))
        .child(entry(hollow, "Subagent"))
}

fn entry(sign: Div, name: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .label()
        .whitespace_nowrap()
        .child(sign)
        .child(name)
}
