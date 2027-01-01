use gpui_kit::{
    App, Axis, Div, ElementId, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window, base::Button, div,
    prelude::FluentBuilder, px,
};

use super::{
    ActivityByHour, Chart, Clicked, CostOverTime,
    compactions::{FILLED, HOLLOW, WIDTH_OF_HOLLOW},
    cost::Entry,
};
use crate::ui::{
    ActiveColours, FocusRingInside, HoverText, Roving, TextStyles,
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

impl RenderOnce for CostLegend {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let entries = self.chart.read(cx).figure().legend();
        let stops: Vec<_> = entries.map(|entry| stop_of(&entry)).collect();
        let roving = Roving::of("cost-legend-stops".into(), &stops, window, cx);
        let figure = self.chart.read(cx).figure();
        let buttons = figure.legend().zip(&stops).filter_map(|(entry, stop)| {
            let roving = roving.read(cx);
            Some(self.button(&entry, stop, &roving.stop(stop)?, roving.is_current(stop), cx))
        });
        let buttons: Vec<_> = buttons.collect();
        div()
            .id("cost-legend")
            .test_support()
            .role(Role::Group)
            .aria_label(if figure.is_by_model() { "Models" } else { "Projects" })
            .on_key_down(move |event, window, cx| {
                Roving::follow_key(&roving, &stops, Axis::Horizontal, event, window, cx);
            })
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
    fn button(
        &self,
        entry: &Entry,
        stop: &ElementId,
        focus: &FocusHandle,
        is_stop: bool,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let colours = cx.colours();
        let chart = self.chart.clone();
        let kind = entry.kind;
        let name: Div = div().min_w_0().truncate().child(entry.name.to_owned());
        let is_by_model = chart.read(cx).figure().is_by_model();
        let sentence = SharedString::from(format!("{}, {}", entry.name, entry.amount));
        Button::new(stop.clone())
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

fn stop_of(entry: &Entry) -> ElementId {
    let id = entry
        .group
        .map_or_else(|| "others".to_owned(), |group| format!("{group:?}"));
    SharedString::from(id).into()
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
